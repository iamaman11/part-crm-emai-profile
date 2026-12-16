#![forbid(unsafe_code)]
#![cfg_attr(windows, windows_subsystem = "windows")]

use bridge_domain::ClaimUri;
use profile_bridge::device_pairing::{
    DevicePairingBootstrapError, DevicePairingCompleteUri, DevicePairingStartUri,
    PAIRING_COMPLETE_URI_PREFIX, PAIRING_START_URI_PREFIX, run_pairing_complete, run_pairing_start,
};
use profile_bridge::generation_initialization::{
    INITIAL_OPEN_URI_PREFIX, InitialProfileOpen, SAVE_STATUS_URI_PREFIX,
};
use profile_bridge::installed_connection::ControlPlaneOrigin;
use profile_bridge::local_profile_delete::{
    READY_LOCAL_COPY_URI_PREFIX, ReadyLocalCopyEviction, TERMINAL_DELETE_URI_PREFIX,
    TerminalProfileDelete,
};
use profile_bridge::shipping_composition::run_closed_profile_sync;
use profile_bridge::shipping_composition::{
    ShippingCompositionError, ShippingDeliveryCommand, run_delivery_command,
};
use profile_bridge::user_diagnostics::UserDiagnostic;
use profile_bridge::user_diagnostics::report::{self, Cause, Cloud, Outcome, Stage};
use std::time::Instant;

const REPORT_COPY_URI: &str = "profilebridge://diagnostics/copy";
use profile_bridge::windows_delivery_handoff::{
    FIRST_INSTALL_ARGUMENT, HANDOFF_ACTIVATE_ARGUMENT, HANDOFF_ARRIVAL_ARGUMENT,
};
use profile_bridge::windows_delivery_install::{
    NativeInstallerError, PREPARE_INSTALL_ARGUMENT, PREPARED_DIRECTORY_PREFIX, S1_OBSERVE_ARGUMENT,
    run_install_preparation, run_s1_observation,
};
use std::env;
use std::fmt;
use std::path::PathBuf;
use std::process::ExitCode;
use zeroize::Zeroizing;

fn main() -> ExitCode {
    #[cfg(windows)]
    {
        // Only the adapter's explicit allowlisted fields; never dependency HTTP tracing.
        use tracing_subscriber::Layer;
        use tracing_subscriber::filter::Targets;
        use tracing_subscriber::layer::SubscriberExt;
        let layer = tracing_subscriber::fmt::layer()
            .json()
            .with_writer(std::io::stderr)
            .with_filter(
                Targets::new().with_target("profile_bridge_transport", tracing::Level::INFO),
            );
        let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry().with(layer));
    }
    let internal_sync = env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--sync-closed");
    match run(env::args()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let argument = env::args_os().nth(1);
            if rejected_native_open(argument.as_deref().and_then(|arg| arg.to_str()), error) {
                report::record_current(
                    Stage::OpenRequested,
                    Outcome::Failed,
                    Cloud::Unknown,
                    Cause::RuntimeContract,
                    0,
                );
            }
            if matches!(
                error,
                BridgeCliError::LaunchFailed(ShippingCompositionError::LocalDelete(
                    profile_bridge::local_profile_delete::TerminalDeleteError::UserDeclined
                ))
            ) {
                // The native default-NO dialog already received the user's
                // decision. Do not show a second modal or claim a deletion.
                return ExitCode::SUCCESS;
            }
            // The optional one-shot cloud Sync must never open a desktop dialog
            // after a successful local Camoufox Close. The original dirty
            // marker survives all cloud failures.
            if internal_sync {
                eprintln!("BRIDGE_CLOUD_SYNC_UNCONFIRMED;{error}");
                return ExitCode::from(2);
            }
            // S1 outcomes are machine-readable and fail closed without showing a
            // desktop dialog or writing a normal runtime diagnostic report.
            if matches!(error, BridgeCliError::S1NotReady) {
                eprintln!("BRIDGE_S1_NOT_READY");
                return ExitCode::from(3);
            }
            eprintln!("{error}");
            error.diagnostic().show_desktop();
            ExitCode::from(2)
        }
    }
}

// Parsing precedes normal operation reporting. Preserve a redacted witness
// of a rejected native Open without logging its URI or starting a browser.
fn rejected_native_open(argument: Option<&str>, error: BridgeCliError) -> bool {
    argument.is_some_and(|value| value.starts_with("profilebridge://open/"))
        && matches!(
            error,
            BridgeCliError::InvalidClaimUri | BridgeCliError::UnexpectedArgument
        )
}

fn run<I>(arguments: I) -> Result<(), BridgeCliError>
where
    I: IntoIterator<Item = String>,
{
    let command = parse_command(arguments)?;
    let installation_root = match &command {
        BridgeCommand::PrepareInstallation(_, root) => Some(root.clone()),
        _ => None,
    };
    let stage = match &command {
        BridgeCommand::PrepareInstallation(..) | BridgeCommand::ReadOnlyS1(..) => {
            Stage::InstallPrepare
        }
        BridgeCommand::InitialProfile(_) => Stage::OpenRequested,
        BridgeCommand::SyncClosed(_) => Stage::CloudSaveAttempt,
        BridgeCommand::SaveStatus(_) => Stage::CloudSaveAttempt,
        BridgeCommand::TerminalDelete(_) | BridgeCommand::ReadyLocalCopyEviction(_) => {
            Stage::LocalDelete
        }
        BridgeCommand::PairingStart(_) | BridgeCommand::PairingComplete(_) => Stage::Pairing,
        BridgeCommand::DeliveryActivateStaged => Stage::InstallActivate,
        BridgeCommand::DeliveryInstallStaged(_) | BridgeCommand::DeliveryHandoffArrived => {
            Stage::Delivery
        }
        BridgeCommand::CopyDiagnostics => Stage::Delivery,
    };
    let report_operation = !matches!(
        &command,
        BridgeCommand::CopyDiagnostics
            | BridgeCommand::ReadOnlyS1(..)
            | BridgeCommand::SaveStatus(_)
    );
    let observe = |outcome, cause, elapsed| {
        if let Some(root) = &installation_root {
            report::record_at(root, stage, outcome, Cloud::Unknown, cause, elapsed);
        } else {
            report::record_current(stage, outcome, Cloud::Unknown, cause, elapsed);
        }
    };
    if report_operation {
        observe(Outcome::Started, Cause::None, 0);
    }
    let start = Instant::now();
    let result = match command {
        BridgeCommand::ReadOnlyS1(bundle, root, copy_root) => {
            let observation = run_s1_observation(&bundle, &root, copy_root.as_deref());
            let ready = serde_json::from_str::<serde_json::Value>(&observation)
                .ok()
                .and_then(|report| {
                    report
                        .get("verdict")
                        .and_then(serde_json::Value::as_str)
                        .map(|verdict| verdict == "READY")
                })
                .unwrap_or(false);
            println!("{observation}");
            if ready {
                Ok(())
            } else {
                Err(BridgeCliError::S1NotReady)
            }
        }
        BridgeCommand::PrepareInstallation(bundle, root) => {
            let result = run_install_preparation(&bundle, &root);
            if let Ok(directory) = &result {
                println!("{PREPARED_DIRECTORY_PREFIX}{directory}");
            }
            // Capture the complete typed verdict for setup before enforcing the exit gate.
            // Human diagnostics stay separate and contain no paths or installer inputs.
            println!(
                "{}",
                serde_json::json!({
                    "schema_version": 1,
                    "kind": "WINDOWS_PROFILE_BRIDGE_INSTALLATION_PREPARATION_OUTCOME",
                    "result": if result.is_ok() { "PREPARED" } else { "FAILED" },
                    "owner_verdict": result.as_ref().err().map(|error| format!("{error:?}")),
                    "activation_performed": false,
                    "health_verified": false,
                })
            );
            result
                .map(|_| ())
                .map_err(BridgeCliError::InstallationFailed)
        }
        BridgeCommand::InitialProfile(intent) => {
            profile_bridge::shipping_composition::run_initial_profile(&intent)
                .map_err(BridgeCliError::LaunchFailed)
        }
        BridgeCommand::SyncClosed(intent) => {
            run_closed_profile_sync(&intent).map_err(BridgeCliError::LaunchFailed)
        }
        BridgeCommand::SaveStatus(intent) => {
            profile_bridge::shipping_composition::show_profile_save_status(&intent)
                .map_err(BridgeCliError::LaunchFailed)
        }
        BridgeCommand::TerminalDelete(intent) => {
            profile_bridge::shipping_composition::run_terminal_profile_delete(&intent)
                .map_err(BridgeCliError::LaunchFailed)
        }
        BridgeCommand::ReadyLocalCopyEviction(intent) => {
            profile_bridge::shipping_composition::run_ready_local_copy_eviction(&intent)
                .map_err(BridgeCliError::LaunchFailed)
        }
        BridgeCommand::PairingStart(uri) => {
            run_pairing_start(&uri).map_err(BridgeCliError::PairingFailed)
        }
        BridgeCommand::PairingComplete(uri) => {
            run_pairing_complete(&uri).map_err(BridgeCliError::PairingFailed)
        }
        BridgeCommand::DeliveryActivateStaged => {
            run_delivery_command(ShippingDeliveryCommand::ActivateStaged)
                .map_err(BridgeCliError::DeliveryFailed)
        }
        BridgeCommand::DeliveryInstallStaged(origin) => {
            run_delivery_command(ShippingDeliveryCommand::InstallStaged(origin))
                .map_err(BridgeCliError::DeliveryFailed)
        }
        BridgeCommand::DeliveryHandoffArrived => {
            run_delivery_command(ShippingDeliveryCommand::HandoffArrived)
                .map_err(BridgeCliError::DeliveryFailed)
        }
        BridgeCommand::CopyDiagnostics => copy_diagnostics(),
    };
    if report_operation {
        let cause = diagnostic_cause(&result);
        let elapsed = u64::try_from(start.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .min(86_400_000);
        // A completed launch command is not proof of a currently open browser:
        // it may have completed delivery recovery or a controlled close/save.
        // Only the operator's live Ready and exact Save witnesses are positive.
        let outcome = match (&result, stage) {
            (Ok(()), Stage::OpenRequested) => Outcome::Observed,
            (Ok(()), _) => Outcome::Succeeded,
            (Err(_), _) => Outcome::Failed,
        };
        observe(outcome, cause, elapsed);
        // The single Save owner records CloudSaveConfirmed only after exact
        // CURRENT and the clean native marker are proven. A no-op or a second
        // closed-Sync invocation must not fabricate a successful Save receipt.
        if result.is_ok()
            && stage == Stage::InstallPrepare
            && let Some(root) = &installation_root
        {
            report::record_at(
                root,
                Stage::InstallVerified,
                Outcome::Observed,
                Cloud::Unknown,
                Cause::None,
                elapsed,
            );
        }
    }
    result
}

// Preserve specific native owner outcomes in the bounded, non-authoritative
// observation log. This does not authorize retries, profile Open or cloud Save.
fn diagnostic_cause(result: &Result<(), BridgeCliError>) -> Cause {
    match result {
        Ok(()) => Cause::None,
        Err(BridgeCliError::InstallationFailed(_)) => Cause::InstallBlocked,
        #[cfg(windows)]
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::LocalOpen(
            profile_bridge::local_browser_open::LocalOpenError::InvalidLocalWorkspace,
        ))) => Cause::BrowserLocalCacheUnavailable,
        #[cfg(windows)]
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::LocalOpen(
            profile_bridge::local_browser_open::LocalOpenError::ProfileBusy,
        ))) => Cause::BrowserProfileBusy,
        #[cfg(windows)]
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::LocalOpen(
            profile_bridge::local_browser_open::LocalOpenError::OperationInProgress,
        ))) => Cause::BrowserOperationInProgress,
        #[cfg(windows)]
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::LocalOpen(
            profile_bridge::local_browser_open::LocalOpenError::BrowserNotClosedCleanly,
        ))) => Cause::BrowserRecoveryRequired,
        #[cfg(windows)]
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::LocalOpen(
            profile_bridge::local_browser_open::LocalOpenError::BrowserLaunchFailed,
        ))) => Cause::BrowserRuntimeLaunchFailed,
        #[cfg(windows)]
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::LocalOpen(
            profile_bridge::local_browser_open::LocalOpenError::BrowserExitedBeforeReady,
        ))) => Cause::RuntimeClosed,
        #[cfg(windows)]
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::LocalOpen(
            profile_bridge::local_browser_open::LocalOpenError::IdentityPreparation,
        ))) => Cause::BrowserIdentityPreparationFailed,
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::LocalDelete(
            profile_bridge::local_profile_delete::TerminalDeleteError::AuthorizationUnconfirmed,
        ))) => Cause::LocalDeleteCloudUnconfirmed,
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::RestoreUnavailable)) => {
            Cause::CloudRestoreUnavailable
        }
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::SyncUnconfirmed)) => {
            Cause::CloudSaveFailed
        }
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::SyncLeaseConflict)) => {
            Cause::CoordinatorLeaseConflict
        }
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::SyncServerRejected)) => {
            Cause::CloudSaveRejected
        }
        Err(BridgeCliError::LaunchFailed(ShippingCompositionError::SyncVersionConflict)) => {
            Cause::LocalStateUncertain
        }
        Err(BridgeCliError::LaunchFailed(_)) => Cause::BrowserUnavailable,
        Err(_) => Cause::OtherSafeFailure,
    }
}

fn copy_diagnostics() -> Result<(), BridgeCliError> {
    #[cfg(windows)]
    {
        let text = report::report_current();
        if !windows_desktop_ui::copy_redacted_report(&text) {
            return Err(BridgeCliError::DiagnosticsUnavailable);
        }
        windows_desktop_ui::show_report_copied();
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err(BridgeCliError::DiagnosticsUnavailable)
    }
}

enum BridgeCommand {
    PrepareInstallation(PathBuf, PathBuf),
    ReadOnlyS1(PathBuf, PathBuf, Option<PathBuf>),
    InitialProfile(InitialProfileOpen),
    SyncClosed(InitialProfileOpen),
    SaveStatus(InitialProfileOpen),
    TerminalDelete(TerminalProfileDelete),
    ReadyLocalCopyEviction(ReadyLocalCopyEviction),
    PairingStart(DevicePairingStartUri),
    PairingComplete(DevicePairingCompleteUri),
    DeliveryActivateStaged,
    DeliveryInstallStaged(ControlPlaneOrigin),
    DeliveryHandoffArrived,
    CopyDiagnostics,
}

fn parse_command<I>(arguments: I) -> Result<BridgeCommand, BridgeCliError>
where
    I: IntoIterator<Item = String>,
{
    let mut arguments = arguments.into_iter();
    let _program = arguments.next();
    let argument = Zeroizing::new(
        arguments
            .next()
            .ok_or(BridgeCliError::MissingLaunchArgument)?,
    );
    if argument.as_str() == S1_OBSERVE_ARGUMENT {
        let bundle = PathBuf::from(
            arguments
                .next()
                .ok_or(BridgeCliError::InvalidInstallationArgument)?,
        );
        let root = PathBuf::from(
            arguments
                .next()
                .ok_or(BridgeCliError::InvalidInstallationArgument)?,
        );
        let copy_root = arguments.next().map(PathBuf::from);
        if arguments.next().is_some()
            || !bundle.is_absolute()
            || !root.is_absolute()
            || copy_root.as_ref().is_some_and(|path| !path.is_absolute())
        {
            return Err(BridgeCliError::InvalidInstallationArgument);
        }
        return Ok(BridgeCommand::ReadOnlyS1(bundle, root, copy_root));
    }
    if argument.as_str() == PREPARE_INSTALL_ARGUMENT {
        let bundle = PathBuf::from(
            arguments
                .next()
                .ok_or(BridgeCliError::InvalidInstallationArgument)?,
        );
        let root = PathBuf::from(
            arguments
                .next()
                .ok_or(BridgeCliError::InvalidInstallationArgument)?,
        );
        if arguments.next().is_some() {
            return Err(BridgeCliError::UnexpectedArgument);
        }
        if !bundle.is_absolute() || !root.is_absolute() {
            return Err(BridgeCliError::InvalidInstallationArgument);
        }
        return Ok(BridgeCommand::PrepareInstallation(bundle, root));
    }
    if argument.as_str() == FIRST_INSTALL_ARGUMENT {
        let origin = arguments
            .next()
            .ok_or(BridgeCliError::InvalidInstallationArgument)?;
        if arguments.next().is_some() {
            return Err(BridgeCliError::UnexpectedArgument);
        }
        return ControlPlaneOrigin::parse(origin)
            .map(BridgeCommand::DeliveryInstallStaged)
            .map_err(|_| BridgeCliError::InvalidInstallationArgument);
    }
    if argument.as_str() == "--sync-closed" {
        let uri = arguments
            .next()
            .ok_or(BridgeCliError::MissingLaunchArgument)?;
        if arguments.next().is_some() {
            return Err(BridgeCliError::UnexpectedArgument);
        }
        return InitialProfileOpen::parse(&uri)
            .map(BridgeCommand::SyncClosed)
            .map_err(|_| BridgeCliError::InvalidClaimUri);
    }
    if arguments.next().is_some() {
        return Err(BridgeCliError::UnexpectedArgument);
    }
    match argument.as_str() {
        HANDOFF_ACTIVATE_ARGUMENT => Ok(BridgeCommand::DeliveryActivateStaged),
        HANDOFF_ARRIVAL_ARGUMENT => Ok(BridgeCommand::DeliveryHandoffArrived),
        REPORT_COPY_URI => Ok(BridgeCommand::CopyDiagnostics),
        value if value.starts_with(INITIAL_OPEN_URI_PREFIX) => InitialProfileOpen::parse(value)
            .map(BridgeCommand::InitialProfile)
            .map_err(|_| BridgeCliError::InvalidClaimUri),
        value if value.starts_with(SAVE_STATUS_URI_PREFIX) => {
            InitialProfileOpen::parse_save_status(value)
                .map(BridgeCommand::SaveStatus)
                .map_err(|_| BridgeCliError::InvalidClaimUri)
        }
        value if value.starts_with(TERMINAL_DELETE_URI_PREFIX) => {
            TerminalProfileDelete::parse(value)
                .map(BridgeCommand::TerminalDelete)
                .map_err(|_| BridgeCliError::InvalidClaimUri)
        }
        value if value.starts_with(READY_LOCAL_COPY_URI_PREFIX) => {
            ReadyLocalCopyEviction::parse(value)
                .map(BridgeCommand::ReadyLocalCopyEviction)
                .map_err(|_| BridgeCliError::InvalidClaimUri)
        }
        value if value.starts_with(PAIRING_START_URI_PREFIX) => DevicePairingStartUri::parse(value)
            .map(BridgeCommand::PairingStart)
            .map_err(|_| BridgeCliError::InvalidPairingUri),
        value if value.starts_with(PAIRING_COMPLETE_URI_PREFIX) => {
            DevicePairingCompleteUri::parse(value)
                .map(BridgeCommand::PairingComplete)
                .map_err(|_| BridgeCliError::InvalidPairingUri)
        }
        // Retain strict parsing only to reject obsolete claim handoffs at
        // the protocol boundary. Never dispatch them to the retired managed
        // Open/Save lifecycle.
        _ => {
            let _ = ClaimUri::parse(&argument);
            Err(BridgeCliError::InvalidClaimUri)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BridgeCliError {
    InstallationFailed(NativeInstallerError),
    MissingLaunchArgument,
    UnexpectedArgument,
    InvalidClaimUri,
    InvalidPairingUri,
    InvalidInstallationArgument,
    LaunchFailed(ShippingCompositionError),
    PairingFailed(DevicePairingBootstrapError),
    DeliveryFailed(ShippingCompositionError),
    DiagnosticsUnavailable,
    S1NotReady,
}

impl BridgeCliError {
    const fn diagnostic(self) -> UserDiagnostic {
        match self {
            Self::InstallationFailed(error) => UserDiagnostic::Installation(error),
            Self::MissingLaunchArgument => UserDiagnostic::StartFromApplication,
            Self::DiagnosticsUnavailable | Self::S1NotReady => UserDiagnostic::ReportUnavailable,
            Self::UnexpectedArgument
            | Self::InvalidClaimUri
            | Self::InvalidPairingUri
            | Self::InvalidInstallationArgument => UserDiagnostic::InvalidHandoff,
            Self::LaunchFailed(error) | Self::DeliveryFailed(error) => {
                UserDiagnostic::Launch(error)
            }
            Self::PairingFailed(error) => UserDiagnostic::Pairing(error),
        }
    }
}

impl fmt::Display for BridgeCliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let diagnosis = self.diagnostic();
        write!(formatter, "{}: {}", diagnosis.code(), diagnosis.message())
    }
}

impl std::error::Error for BridgeCliError {}

#[cfg(test)]
mod tests {
    use super::FIRST_INSTALL_ARGUMENT;
    use super::{
        BridgeCliError, BridgeCommand, diagnostic_cause, parse_command, rejected_native_open,
    };
    use profile_bridge::shipping_composition::ShippingCompositionError;
    use profile_bridge::user_diagnostics::report::Cause;
    use profile_bridge::windows_delivery_handoff::{
        HANDOFF_ACTIVATE_ARGUMENT, HANDOFF_ARRIVAL_ARGUMENT,
    };

    #[test]
    fn rejected_open_is_observable_before_normal_command_reporting() {
        let uri = "profilebridge://open/v2/invalid";
        assert!(rejected_native_open(
            Some(uri),
            BridgeCliError::InvalidClaimUri
        ));
        assert!(rejected_native_open(
            Some(uri),
            BridgeCliError::UnexpectedArgument
        ));
        assert!(!rejected_native_open(
            Some("profilebridge://diagnostics/copy"),
            BridgeCliError::InvalidClaimUri,
        ));
        assert!(!rejected_native_open(
            Some(uri),
            BridgeCliError::LaunchFailed(ShippingCompositionError::Configuration),
        ));
        assert!(!rejected_native_open(None, BridgeCliError::InvalidClaimUri));
    }

    #[test]
    fn diagnostic_projection_does_not_fabricate_a_profile_busy_failure() {
        assert_eq!(diagnostic_cause(&Ok(())), Cause::None);
        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                ShippingCompositionError::Configuration,
            ))),
            Cause::BrowserUnavailable,
        );
        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::DeliveryFailed(
                ShippingCompositionError::Configuration,
            ))),
            Cause::OtherSafeFailure,
        );
    }

    #[test]
    fn unconfirmed_local_delete_is_not_mislabeled_as_browser_unavailable() {
        use profile_bridge::local_profile_delete::TerminalDeleteError;

        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                ShippingCompositionError::LocalDelete(
                    TerminalDeleteError::AuthorizationUnconfirmed
                ),
            ))),
            Cause::LocalDeleteCloudUnconfirmed,
        );
        for other in [
            TerminalDeleteError::LocalBusy,
            TerminalDeleteError::LocalFilesystem,
            TerminalDeleteError::LocalNotClean,
            TerminalDeleteError::UserDeclined,
        ] {
            assert_ne!(
                diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                    ShippingCompositionError::LocalDelete(other),
                ))),
                Cause::LocalDeleteCloudUnconfirmed,
                "{other:?} does not imply an unconfirmed cloud readback",
            );
        }
    }

    #[test]
    fn sync_restore_refusals_keep_their_safe_phase_in_cli_diagnostics() {
        for (error, expected) in [
            (
                ShippingCompositionError::RestoreUnavailable,
                Cause::CloudRestoreUnavailable,
            ),
            (
                ShippingCompositionError::SyncUnconfirmed,
                Cause::CloudSaveFailed,
            ),
            (
                ShippingCompositionError::SyncLeaseConflict,
                Cause::CoordinatorLeaseConflict,
            ),
            (
                ShippingCompositionError::SyncServerRejected,
                Cause::CloudSaveRejected,
            ),
            (
                ShippingCompositionError::SyncVersionConflict,
                Cause::LocalStateUncertain,
            ),
        ] {
            assert_eq!(
                diagnostic_cause(&Err(BridgeCliError::LaunchFailed(error))),
                expected,
                "{error:?} must not collapse into BrowserUnavailable",
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn exact_native_profile_busy_reaches_existing_typed_diagnostic() {
        use profile_bridge::local_browser_open::LocalOpenError;

        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                ShippingCompositionError::LocalOpen(LocalOpenError::InvalidLocalWorkspace),
            ))),
            Cause::BrowserLocalCacheUnavailable,
        );
        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                ShippingCompositionError::LocalOpen(LocalOpenError::ProfileBusy),
            ))),
            Cause::BrowserProfileBusy,
        );
        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                ShippingCompositionError::LocalOpen(LocalOpenError::BrowserNotClosedCleanly),
            ))),
            Cause::BrowserRecoveryRequired,
        );
        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                ShippingCompositionError::LocalOpen(LocalOpenError::BrowserLaunchFailed),
            ))),
            Cause::BrowserRuntimeLaunchFailed,
        );
        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                ShippingCompositionError::LocalOpen(LocalOpenError::BrowserExitedBeforeReady),
            ))),
            Cause::RuntimeClosed,
        );
        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                ShippingCompositionError::LocalOpen(LocalOpenError::IdentityPreparation),
            ))),
            Cause::BrowserIdentityPreparationFailed,
        );
        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                ShippingCompositionError::LocalOpen(LocalOpenError::OperationInProgress),
            ))),
            Cause::BrowserOperationInProgress,
        );
        assert_eq!(
            diagnostic_cause(&Err(BridgeCliError::LaunchFailed(
                ShippingCompositionError::LocalOpen(LocalOpenError::LaunchConfirmation),
            ))),
            Cause::BrowserUnavailable,
        );
    }

    #[test]
    fn one_shot_sync_admits_only_exact_v2_native_profile() {
        let uri = "profilebridge://open/v2/tenant_01JSYNC/actor_01JSYNC/profile_01JSYNC/1/DRAFT";
        assert!(matches!(
            parse_command([
                "profile-bridge".to_owned(),
                "--sync-closed".to_owned(),
                uri.to_owned()
            ]),
            Ok(BridgeCommand::SyncClosed(_))
        ));
        for invalid in [
            "profilebridge://open/v1/tenant_01JSYNC/actor_01JSYNC/profile_01JSYNC/1",
            "profilebridge://open/v2/tenant_01JSYNC/actor_01JSYNC/profile_01JSYNC/1",
            "profilebridge://claim/claim_01JSYNC",
        ] {
            assert!(
                parse_command([
                    "profile-bridge".to_owned(),
                    "--sync-closed".to_owned(),
                    invalid.to_owned(),
                ])
                .is_err()
            );
        }
        assert!(
            parse_command([
                "profile-bridge".to_owned(),
                "--sync-closed".to_owned(),
                uri.to_owned(),
                "extra".to_owned(),
            ])
            .is_err()
        );
    }

    #[test]
    fn save_status_uri_cannot_dispatch_open_or_internal_sync() {
        let uri =
            "profilebridge://save-status/v1/tenant_01JSYNC/actor_01JSYNC/profile_01JSYNC/7/READY";
        assert!(matches!(
            parse_command(["profile-bridge".into(), uri.into()]),
            Ok(BridgeCommand::SaveStatus(intent)) if intent.expected_version == 7
        ));
        assert!(
            parse_command(["profile-bridge".into(), "--sync-closed".into(), uri.into()]).is_err()
        );
        for invalid in [
            "profilebridge://save-status/v1/tenant_01JSYNC/actor_01JSYNC/profile_01JSYNC/0/READY",
            "profilebridge://save-status/v1/tenant_01JSYNC/actor_01JSYNC/profile_01JSYNC/7/DELETED",
            "profilebridge://save-status/v1/tenant_01JSYNC/actor_01JSYNC/profile_01JSYNC/7/READY?retry=1",
        ] {
            assert!(parse_command(["profile-bridge".into(), invalid.into()]).is_err());
        }
    }

    #[test]
    fn terminal_delete_uri_is_one_bounded_native_command_not_open() {
        assert!(matches!(
            parse_command([
                "profile-bridge".to_owned(),
                "profilebridge://delete/v1/tenant_delete_test_01/actor_delete_test_01/profile_delete_test_01/4".to_owned(),
            ]),
            Ok(BridgeCommand::TerminalDelete(_))
        ));
        for uri in [
            "profilebridge://delete/v1/tenant_delete_test_01/actor_delete_test_01/profile_delete_test_01/4/extra",
            "profilebridge://delete/v1/tenant_delete_test_01/actor_delete_test_01/profile_delete_test_01/0",
        ] {
            assert!(parse_command(["profile-bridge".to_owned(), uri.to_owned()]).is_err());
        }
    }

    #[test]
    fn old_claim_and_v1_user_open_are_not_supported_application_modes() {
        for obsolete in [
            "profilebridge://claim/claim_01JBRIDGE_FEASIBILITY",
            "profilebridge://open/v1/tenant_01JBRIDGE/actor_01JBRIDGE/profile_01JBRIDGE/1",
        ] {
            assert_eq!(
                parse_command(["profile-bridge".to_owned(), obsolete.to_owned()]).err(),
                Some(BridgeCliError::InvalidClaimUri),
            );
        }
    }

    #[test]
    fn local_diagnostic_export_is_exact_and_has_no_remote_input()
    -> Result<(), Box<dyn std::error::Error>> {
        let parsed = parse_command([
            "profile-bridge".to_owned(),
            super::REPORT_COPY_URI.to_owned(),
        ])?;
        assert!(matches!(parsed, BridgeCommand::CopyDiagnostics));
        for invalid in [
            "profilebridge://diagnostics/copy?origin=https://untrusted.invalid",
            "profilebridge://diagnostics/copy/other",
            "profilebridge://diagnostics/export",
        ] {
            assert!(parse_command(["profile-bridge".to_owned(), invalid.to_owned()]).is_err());
        }
        assert!(
            parse_command([
                "profile-bridge".to_owned(),
                super::REPORT_COPY_URI.to_owned(),
                "unexpected".to_owned(),
            ])
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn pairing_commands_are_bounded_and_completion_tokens_are_redacted()
    -> Result<(), Box<dyn std::error::Error>> {
        let BridgeCommand::PairingStart(start) = parse_command([
            "profile-bridge".to_owned(),
            "profilebridge://pair/start/tenant_01JPAIR/device_01JPAIR".to_owned(),
        ])?
        else {
            return Err("expected pairing start command".into());
        };
        assert_eq!(start.device_id().as_str(), "device_01JPAIR");

        let pairing = "a".repeat(64);
        let challenge = "b".repeat(64);
        let nonce = "c".repeat(64);
        let callback = format!(
            "profilebridge://pair/complete/tenant_01JPAIR/actor_01JPAIR/device_01JPAIR/{pairing}/{challenge}/{nonce}/123456789"
        );
        let BridgeCommand::PairingComplete(complete) =
            parse_command(["profile-bridge".to_owned(), callback])?
        else {
            return Err("expected pairing completion command".into());
        };
        let debug = format!("{complete:?}");
        assert!(!debug.contains(&pairing));
        assert!(!debug.contains(&challenge));
        let error = BridgeCliError::PairingFailed(super::DevicePairingBootstrapError::Rejected);
        assert!(!error.to_string().contains(&pairing));
        assert!(!error.to_string().contains(&challenge));
        Ok(())
    }

    #[test]
    fn s1_read_only_command_requires_two_absolute_paths_without_extra_effect_args()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = std::env::temp_dir();
        let bundle = tmp.join("new-signed-bundle").to_string_lossy().into_owned();
        let root = tmp.join("original-install").to_string_lossy().into_owned();
        let parsed = parse_command([
            "profile-bridge".to_owned(),
            super::S1_OBSERVE_ARGUMENT.to_owned(),
            bundle.clone(),
            root.clone(),
        ])?;
        assert!(matches!(parsed, BridgeCommand::ReadOnlyS1(_, _, None)));
        let copy = tmp
            .join("verified-external-copy")
            .to_string_lossy()
            .into_owned();
        let with_copy = parse_command([
            "profile-bridge".to_owned(),
            super::S1_OBSERVE_ARGUMENT.to_owned(),
            bundle.clone(),
            root.clone(),
            copy.clone(),
        ])?;
        assert!(matches!(
            with_copy,
            BridgeCommand::ReadOnlyS1(_, _, Some(_))
        ));
        for args in [
            vec![super::S1_OBSERVE_ARGUMENT.to_owned(), bundle.clone()],
            vec![
                super::S1_OBSERVE_ARGUMENT.to_owned(),
                "relative".to_owned(),
                root.clone(),
            ],
            vec![
                super::S1_OBSERVE_ARGUMENT.to_owned(),
                bundle.clone(),
                "relative".to_owned(),
            ],
            vec![
                super::S1_OBSERVE_ARGUMENT.to_owned(),
                bundle.clone(),
                root.clone(),
                "--delivery-prepare".to_owned(),
            ],
            vec![
                super::S1_OBSERVE_ARGUMENT.to_owned(),
                bundle,
                root,
                copy,
                "extra".to_owned(),
            ],
        ] {
            assert!(
                parse_command(std::iter::once("profile-bridge".to_owned()).chain(args),).is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn installer_preparation_requires_exactly_two_absolute_machine_paths()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir();
        let bundle = directory
            .join("installer-bundle")
            .to_string_lossy()
            .into_owned();
        let root = directory
            .join("installed-bridge")
            .to_string_lossy()
            .into_owned();
        let prefix = [
            "profile-bridge",
            profile_bridge::windows_delivery_install::PREPARE_INSTALL_ARGUMENT,
        ];
        let mut valid = prefix.map(str::to_owned).to_vec();
        valid.extend([bundle.clone(), root.clone()]);
        assert!(matches!(
            parse_command(valid)?,
            BridgeCommand::PrepareInstallation(_, _)
        ));
        for suffix in [
            vec![],
            vec![bundle.clone()],
            vec!["relative".to_owned(), root.clone()],
            vec![
                bundle,
                root,
                "profilebridge://claim/private-capability".to_owned(),
            ],
        ] {
            let mut invalid = prefix.map(str::to_owned).to_vec();
            invalid.extend(suffix);
            assert!(parse_command(invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn installer_origin_is_explicit_and_cannot_be_a_handoff_uri() {
        for origin in [
            None,
            Some("http://control.example.com"),
            Some("profilebridge://claim/private_capability"),
            Some("https://control.example.com/path"),
        ] {
            let mut arguments = vec![
                "profile-bridge".to_owned(),
                FIRST_INSTALL_ARGUMENT.to_owned(),
            ];
            if let Some(value) = origin {
                arguments.push(value.to_owned());
            }
            assert_eq!(
                parse_command(arguments).err(),
                Some(BridgeCliError::InvalidInstallationArgument)
            );
        }
    }

    #[test]
    fn delivery_commands_are_bounded_and_carry_no_claim() -> Result<(), Box<dyn std::error::Error>>
    {
        assert!(matches!(
            parse_command([
                "profile-bridge".to_owned(),
                FIRST_INSTALL_ARGUMENT.to_owned(),
                "https://control.example.com".to_owned()
            ])?,
            BridgeCommand::DeliveryInstallStaged(_)
        ));
        assert_eq!(
            parse_command([
                "profile-bridge".to_owned(),
                FIRST_INSTALL_ARGUMENT.to_owned(),
                "https://control.example.com".to_owned(),
                "profilebridge://claim/claim_01JBRIDGE_FEASIBILITY".to_owned(),
            ])
            .err(),
            Some(BridgeCliError::UnexpectedArgument)
        );
        assert!(matches!(
            parse_command([
                "profile-bridge".to_owned(),
                HANDOFF_ACTIVATE_ARGUMENT.to_owned()
            ])?,
            BridgeCommand::DeliveryActivateStaged
        ));
        assert!(matches!(
            parse_command([
                "profile-bridge".to_owned(),
                HANDOFF_ARRIVAL_ARGUMENT.to_owned()
            ])?,
            BridgeCommand::DeliveryHandoffArrived
        ));
        assert_eq!(
            parse_command([
                "profile-bridge".to_owned(),
                HANDOFF_ACTIVATE_ARGUMENT.to_owned(),
                "profilebridge://claim/claim_01JBRIDGE_FEASIBILITY".to_owned(),
            ])
            .err(),
            Some(BridgeCliError::UnexpectedArgument)
        );
        assert_eq!(
            parse_command([
                "profile-bridge".to_owned(),
                HANDOFF_ARRIVAL_ARGUMENT.to_owned(),
                "profilebridge://claim/claim_01JBRIDGE_FEASIBILITY".to_owned(),
            ])
            .err(),
            Some(BridgeCliError::UnexpectedArgument)
        );
        Ok(())
    }

    #[test]
    fn obsolete_historical_probe_cli_is_not_a_supported_application_mode() {
        assert!(
            parse_command([
                "profile-bridge".to_owned(),
                "--verify-historical-candidate".to_owned(),
                "profilebridge://claim/claim_01JBRIDGE_FEASIBILITY".to_owned(),
            ])
            .is_err()
        );
    }

    #[test]
    fn invalid_cli_input_returns_generic_error() {
        let error = parse_command([
            "profile-bridge".to_owned(),
            "profilebridge://claim/secret?leak=true".to_owned(),
        ]);
        assert_eq!(error.err(), Some(BridgeCliError::InvalidClaimUri));
        assert!(
            !BridgeCliError::InvalidClaimUri
                .to_string()
                .contains("secret")
        );
        assert!(
            !BridgeCliError::DeliveryFailed(super::ShippingCompositionError::DeliveryHandoff)
                .to_string()
                .contains("claim_")
        );
    }
}
