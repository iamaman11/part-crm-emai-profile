//! The sole normal Windows browser Open owner: local folder + native Camoufox.
//! Shipping composition supplies confirmed CURRENT; this owner rechecks it under the native writer.
#![forbid(unsafe_code)]

use crate::generation_initialization::{
    InitialProfileOpen, InitialProfileStatus, OpenCurrentAuthority,
};
use crate::local_profile::{BridgeWorkspaceLock, LocalProfileError, MaterializationRoot};
use crate::user_diagnostics::report::{self, Cause, Cloud, Outcome, Stage};
use profile_platform_primitives::{DeviceId, GenerationId};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PYTHON: &str = "python/python.exe";
const ENTRYPOINT: &str = "camouhost/real.py";
const LOCK: &str = "camouhost/runtime-lock.json";
const CONFIG: &str = "camoufox-config.json";
const RENDER_POLICY: &str = "camoufox-render-policy.json";
const SDK_REPLAY: &str = "camoufox-sdk-replay.json";
const NATIVE_RENDER_POLICY: &[u8] = b"{\"canvas_noise\":false,\"schema_version\":1}\n";
const MASKED_RENDER_POLICY: &[u8] = b"{\"canvas_noise\":true,\"schema_version\":1}\n";
const USER_DATA: &str = "user_data";
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const MAX_SDK_REPLAY_BYTES: u64 = MAX_CONFIG_BYTES * 4;
const LOCAL_UNSYNCED: &str = ".local-unsynced";
const LOCAL_UNSYNCED_CONTENT: &[u8] = b"local-unsynced-v2";
const CAMOUHOST_LAUNCH_READY_EVENT: &str = "camouhost_stage phase=launch step=ready";
const CAMOUHOST_IDENTITY_EVENT_PREFIX: &str = "camouhost_identity ";
const CAMOUHOST_NATIVE_CLOSE_EVENT: &str =
    "camouhost_stage phase=close step=browser_context_closed";
const IDENTITY_ACK: &[u8] = b"camouhost-identity-persisted\n";
// Startup timeout is a diagnostic deadline, never permission to release the
// native profile admission while Python may still launch Firefox.
#[cfg(windows)]
const NATIVE_STARTUP_PROOF_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) type NativeReadyObservation = Box<dyn FnOnce() + Send + 'static>;
pub(crate) type ReadyConfirmation = Box<dyn FnOnce() -> bool + Send + 'static>;
pub(crate) type BeforeLaunch =
    Box<dyn FnOnce() -> Result<Option<ReadyConfirmation>, ()> + Send + 'static>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalOpenError {
    InvalidLocalWorkspace,
    RestoreRequired,
    StaleLocalWorkspace,
    RuntimeUnavailable,
    ProfileBusy,
    OperationInProgress,
    IdentityPreparation,
    BrowserLaunchFailed,
    BrowserExitedBeforeReady,
    BrowserNotClosedCleanly,
    LaunchConfirmation,
}
impl fmt::Display for LocalOpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLocalWorkspace => "Local browser folder is unavailable",
            Self::RestoreRequired => "This READY profile has no local copy. Restore the confirmed current version before opening",
            Self::StaleLocalWorkspace => "Local profile identity changed during Open admission; retry without replacing its data",
            Self::RuntimeUnavailable => "Installed Camoufox runtime is unavailable",
            Self::ProfileBusy => "This local browser profile is already in use",
            Self::OperationInProgress => "Another native Open, Close or Sync operation still owns this profile",
            Self::IdentityPreparation => "Local Camoufox identity could not be prepared",
            Self::BrowserLaunchFailed => "Local Camoufox did not start; the existing profile was kept",
            Self::BrowserExitedBeforeReady => {
                "Native Camoufox exited before BrowserReady; local unsynced files were preserved for a normal reopen"
            }
            Self::BrowserNotClosedCleanly => {
                "Browser close was not verified; local files were kept"
            }
            Self::LaunchConfirmation => "Browser runtime launch confirmation was not completed",
        })
    }
}
impl std::error::Error for LocalOpenError {}

// Startup failure and Close failure are different states. A launch failure
// is terminal only after Rust independently proves that no Firefox writer
// owns the local folder. A live/unknown writer remains admitted and unconfirmed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NativeBrowserCompletion {
    SdkClosed,
    NativeWriterReleased,
    RecoveryRequired,
    LaunchFailed,
    PreReadyWriterExited,
    LaunchUnconfirmed,
    CloseUnconfirmed,
}

impl NativeBrowserCompletion {
    const fn confirms_closed_profile(self) -> bool {
        matches!(self, Self::SdkClosed | Self::NativeWriterReleased)
    }
}

/// Exactly one deterministic local working folder per tenant/profile. The
/// cloud object version cannot change its local pathname, and historical
/// generations are not an input to ordinary Open.
fn local_generation(intent: &InitialProfileOpen) -> Result<GenerationId, LocalOpenError> {
    let mut h = Sha256::new();
    h.update(b"profile-bridge/local-current/v2\0");
    h.update(intent.tenant_id.as_str().as_bytes());
    h.update([0]);
    h.update(intent.profile_id.as_str().as_bytes());
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    GenerationId::parse(format!("generation_{hex}"))
        .map_err(|_| LocalOpenError::InvalidLocalWorkspace)
}

pub(crate) fn matches_open_current(
    workspace: &crate::local_profile::GenerationWorkspace,
    authority: &OpenCurrentAuthority,
) -> bool {
    match authority {
        OpenCurrentAuthority::Draft { version } => {
            workspace.base_generation_id().is_none()
                && workspace.profile_version() == *version
                && workspace
                    .pending_sync()
                    .is_none_or(|pending| !pending.is_committed())
        }
        OpenCurrentAuthority::Ready {
            generation,
            version,
            ..
        } => {
            (workspace.base_generation_id() == Some(generation)
                && workspace.profile_version() == *version)
                || (workspace.profile_version().checked_add(1) == Some(*version)
                    && workspace
                        .pending_sync()
                        .is_some_and(|pending| pending.candidate_generation_id() == generation))
        }
    }
}

fn admit_existing_workspace(
    current: crate::local_profile::GenerationWorkspace,
    _intent: &InitialProfileOpen,
) -> Result<crate::local_profile::GenerationWorkspace, LocalOpenError> {
    // Existing local CURRENT is the source of truth for ordinary Open. The
    // CRM projection may be stale or newer after an interrupted Sync; that is
    // a Save/recovery concern, never a reason to block or replace local bytes.
    // The workspace marker and filesystem validation have already succeeded.
    Ok(current)
}

fn recheck_workspace_after_writer_admission(
    root: &MaterializationRoot,
    observed: &crate::local_profile::GenerationWorkspace,
    intent: &InitialProfileOpen,
) -> Result<crate::local_profile::GenerationWorkspace, LocalOpenError> {
    // Read the *current* marker while holding the exclusive workspace lock.
    // Reuse that local CURRENT directly; ordinary Open must not run cloud Sync
    // or compare its version with the CRM projection.
    let current = root
        .open_profile_current(&intent.tenant_id, &intent.profile_id)
        .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
    // The marker may legitimately advance after the preliminary lookup and
    // before this process acquires the OS admission. Reuse the freshly opened
    // local CURRENT; only a changed physical profile path is an identity error.
    if current.path() != observed.path() {
        return Err(LocalOpenError::StaleLocalWorkspace);
    }
    admit_existing_workspace(current, intent)
}

pub(crate) fn prepare_local_workspace(
    root: &MaterializationRoot,
    intent: &InitialProfileOpen,
) -> Result<crate::local_profile::GenerationWorkspace, LocalOpenError> {
    let generation = local_generation(intent)?;
    open_or_create_workspace(root, intent, &generation)
}

fn open_or_create_workspace(
    root: &MaterializationRoot,
    intent: &InitialProfileOpen,
    generation: &GenerationId,
) -> Result<crate::local_profile::GenerationWorkspace, LocalOpenError> {
    match root.open_profile_current(&intent.tenant_id, &intent.profile_id) {
        Ok(current) => admit_existing_workspace(current, intent),
        Err(LocalProfileError::Io(std::io::ErrorKind::NotFound))
            if intent.status == InitialProfileStatus::Draft =>
        {
            match root.create_profile_current(
                &intent.tenant_id,
                &intent.profile_id,
                generation,
                intent.expected_version,
            ) {
                Ok(workspace) => Ok(workspace),
                // Another ordinary Open may have created CURRENT since our
                // first lookup. Reuse only a fully admitted existing folder;
                // the existing OS writer lock resolves competing launches.
                Err(LocalProfileError::TargetAlreadyExists) => {
                    let current = root
                        .open_profile_current(&intent.tenant_id, &intent.profile_id)
                        .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
                    admit_existing_workspace(current, intent)
                }
                Err(_) => Err(LocalOpenError::InvalidLocalWorkspace),
            }
        }
        Err(LocalProfileError::Io(std::io::ErrorKind::NotFound))
            if intent.status == InitialProfileStatus::Ready =>
        {
            Err(LocalOpenError::RestoreRequired)
        }
        Err(_) => Err(LocalOpenError::InvalidLocalWorkspace),
    }
}

fn observe_runtime_ready_line<F>(line: &str, confirmation: &mut Option<F>) -> Option<bool>
where
    F: FnOnce() -> bool,
{
    if line != CAMOUHOST_LAUNCH_READY_EVENT {
        return None;
    }
    confirmation.take().map(|confirm| confirm())
}

/// Only closed, path-free Camouhost observations cross the Python stderr boundary.
/// Everything else may contain SDK diagnostics, configuration or profile data.
/// This is a diagnostic projection, never launch/health/recovery authority.
fn classify_camouhost_diagnostic(line: &str) -> Option<(Stage, Outcome, Cause)> {
    // These are precise SDK *attempt boundaries*, not a claim that the
    // adapter observed its private Firefox launch/new-page/WebGL substeps.
    // Rust records elapsed milliseconds against its existing Open clock.
    if line == "camouhost_stage phase=launch step=identity_gpu_probe_timeout" {
        return Some((
            Stage::CamouhostGpuProbe,
            Outcome::Observed,
            Cause::RuntimeTimeout,
        ));
    }
    if line == "camouhost_stage phase=launch step=identity_gpu_retry_timeout" {
        return Some((
            Stage::CamouhostGpuRetry,
            Outcome::Observed,
            Cause::RuntimeTimeout,
        ));
    }
    let milestone = match line {
        "camouhost_stage phase=startup step=begin" => {
            Some((Stage::CamouhostStartup, Outcome::Started))
        }
        "camouhost_stage phase=startup step=ready" => {
            Some((Stage::CamouhostStartup, Outcome::Observed))
        }
        "camouhost_stage phase=launch step=identity_requested" => {
            Some((Stage::CamouhostIdentity, Outcome::Started))
        }
        "camouhost_stage phase=launch step=identity_fpgen_started" => {
            Some((Stage::CamouhostFpgen, Outcome::Started))
        }
        "camouhost_stage phase=launch step=identity_fpgen_ready" => {
            Some((Stage::CamouhostFpgen, Outcome::Succeeded))
        }
        "camouhost_stage phase=launch step=identity_gpu_probe_started" => {
            Some((Stage::CamouhostGpuProbe, Outcome::Started))
        }
        "camouhost_stage phase=launch step=identity_gpu_probe_native_ready" => {
            Some((Stage::CamouhostGpuProbe, Outcome::Succeeded))
        }
        "camouhost_stage phase=launch step=identity_gpu_retry_started" => {
            Some((Stage::CamouhostGpuRetry, Outcome::Started))
        }
        "camouhost_stage phase=launch step=identity_gpu_retry_native_ready" => {
            Some((Stage::CamouhostGpuRetry, Outcome::Succeeded))
        }
        "camouhost_stage phase=launch step=identity_gpu_fallback_started" => {
            Some((Stage::CamouhostGpuFallback, Outcome::Started))
        }
        "camouhost_stage phase=launch step=identity_gpu_fallback_ready" => {
            Some((Stage::CamouhostGpuFallback, Outcome::Succeeded))
        }
        "camouhost_stage phase=launch step=identity_ready" => {
            Some((Stage::CamouhostIdentity, Outcome::Observed))
        }
        "camouhost_stage phase=launch step=options_ready" => {
            Some((Stage::CamouhostOptionsReady, Outcome::Observed))
        }
        "camouhost_stage phase=launch step=before_browser_enter" => {
            Some((Stage::CamouhostLaunch, Outcome::Observed))
        }
        "camouhost_stage phase=launch step=sdk_enter" => {
            Some((Stage::CamouhostSdkEnter, Outcome::Observed))
        }
        "camouhost_stage phase=launch step=browser_entered" => {
            Some((Stage::CamouhostBrowserEntered, Outcome::Observed))
        }
        "camouhost_stage phase=launch step=network_blocked" => {
            Some((Stage::CamouhostBrowserEntered, Outcome::Observed))
        }
        // BrowserReady has its own one-shot health confirmation and observation.
        "camouhost_stage phase=close step=browser_context_closed" => {
            Some((Stage::BrowserClosed, Outcome::Observed))
        }
        "camouhost_stage phase=close step=playwright_driver_released" => {
            Some((Stage::CamouhostDriverReleased, Outcome::Observed))
        }
        _ => None,
    };
    if let Some((stage, outcome)) = milestone {
        return Some((stage, outcome, Cause::None));
    }
    let (phase, category) = line
        .strip_prefix("camouhost_failure phase=")?
        .split_once(" category=")?;
    let stage = match phase {
        "startup" => Stage::CamouhostStartup,
        "identity" => Stage::CamouhostIdentity,
        "launch" => Stage::CamouhostLaunch,
        "browser_visible" => Stage::BrowserVisible,
        "navigation" => Stage::CamouhostNavigation,
        "close" => Stage::BrowserClosed,
        "cleanup" => Stage::CamouhostCleanup,
        _ => return None,
    };
    let cause = match category {
        "dependency" => Cause::RuntimeDependency,
        "contract" => Cause::RuntimeContract,
        "timeout" => Cause::RuntimeTimeout,
        "io" => Cause::RuntimeIo,
        "browser_closed" => Cause::RuntimeClosed,
        "unexpected" => Cause::RuntimeUnexpected,
        _ => return None,
    };
    Some((stage, Outcome::Failed, cause))
}

fn run_python(
    runtime_root: &Path,
    folder: &Path,
    action: &str,
    before_launch: Option<BeforeLaunch>,
    ready_observation: Option<NativeReadyObservation>,
) -> Result<NativeBrowserCompletion, LocalOpenError> {
    // Never invoke a user-selected executable, shell or remote path.
    for relative in [PYTHON, ENTRYPOINT, LOCK] {
        let file = runtime_root.join(relative);
        let meta = fs::symlink_metadata(file).map_err(|_| LocalOpenError::RuntimeUnavailable)?;
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() == 0 {
            return Err(LocalOpenError::RuntimeUnavailable);
        }
    }

    let executable = runtime_root.join(PYTHON);
    if action == "--local-open" {
        let first_run = ensure_user_data_directory(folder)?;
        let config = if folder.join(CONFIG).exists() {
            Some(read_profile_config(folder)?)
        } else {
            // Official fpgen draws only when DRAFT has no existing browser bytes.
            require_empty_user_data(folder)?;
            None
        };
        let first_identity = config.is_none();
        let mut input = serde_json::to_vec(&serde_json::json!({
            "config_json": config,
            "first_run": first_run,
        }))
        .map_err(|_| LocalOpenError::IdentityPreparation)?;
        input.push(b'\n');
        return run_python_with_input(
            &executable,
            runtime_root,
            folder,
            action,
            before_launch,
            ready_observation,
            Some(&input),
            first_identity,
        );
    }
    run_python_with_input(
        &executable,
        runtime_root,
        folder,
        action,
        before_launch,
        ready_observation,
        None,
        false,
    )
}

fn ensure_user_data_directory(folder: &Path) -> Result<bool, LocalOpenError> {
    let user_data = folder.join(USER_DATA);
    match fs::symlink_metadata(&user_data) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(LocalOpenError::InvalidLocalWorkspace);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&user_data).map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
        }
        Err(_) => return Err(LocalOpenError::InvalidLocalWorkspace),
    }
    let mut entries =
        fs::read_dir(&user_data).map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
    match entries.next() {
        None => Ok(true),
        Some(Ok(_)) => Ok(false),
        Some(Err(_)) => Err(LocalOpenError::InvalidLocalWorkspace),
    }
}

fn require_empty_user_data(folder: &Path) -> Result<(), LocalOpenError> {
    if ensure_user_data_directory(folder)? {
        Ok(())
    } else {
        Err(LocalOpenError::IdentityPreparation)
    }
}

fn read_profile_config(folder: &Path) -> Result<String, LocalOpenError> {
    let path = folder.join(CONFIG);
    let metadata = fs::symlink_metadata(&path).map_err(|_| LocalOpenError::IdentityPreparation)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() > MAX_CONFIG_BYTES
    {
        return Err(LocalOpenError::IdentityPreparation);
    }
    let bytes = fs::read(path).map_err(|_| LocalOpenError::IdentityPreparation)?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| LocalOpenError::IdentityPreparation)?;
    if !value.is_object() {
        return Err(LocalOpenError::IdentityPreparation);
    }
    String::from_utf8(bytes).map_err(|_| LocalOpenError::IdentityPreparation)
}

/// Rust owns the first local config write; the official SDK generated it
/// inside the same process that waits for an acknowledgment before launching.
fn persist_sdk_identity(folder: &Path, raw: &[u8]) -> Result<(), LocalOpenError> {
    let report: serde_json::Value =
        serde_json::from_slice(raw).map_err(|_| LocalOpenError::IdentityPreparation)?;
    let canvas_noise = report
        .get("canvas_noise")
        .and_then(serde_json::Value::as_bool)
        .ok_or(LocalOpenError::IdentityPreparation)?;
    let config_json = report
        .get("camoufox_config_json")
        .and_then(serde_json::Value::as_str)
        .ok_or(LocalOpenError::IdentityPreparation)?;
    let expected_digest = report
        .get("fingerprint_config_sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or(LocalOpenError::IdentityPreparation)?;
    let replay_json = report
        .get("sdk_replay_json")
        .and_then(serde_json::Value::as_str)
        .ok_or(LocalOpenError::IdentityPreparation)?;
    let expected_replay_digest = report
        .get("sdk_replay_sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or(LocalOpenError::IdentityPreparation)?;
    let config_bytes = config_json.as_bytes();
    if config_bytes.is_empty()
        || config_bytes.len() as u64 > MAX_CONFIG_BYTES
        || !config_bytes.ends_with(b"\n")
    {
        return Err(LocalOpenError::IdentityPreparation);
    }
    let actual_digest = Sha256::digest(config_bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join("");
    if actual_digest != expected_digest {
        return Err(LocalOpenError::IdentityPreparation);
    }
    let replay_bytes = replay_json.as_bytes();
    if replay_bytes.is_empty()
        || replay_bytes.len() as u64 > MAX_SDK_REPLAY_BYTES
        || !replay_bytes.ends_with(b"\n")
        || Sha256::digest(replay_bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
            != expected_replay_digest
    {
        return Err(LocalOpenError::IdentityPreparation);
    }
    let replay: serde_json::Value =
        serde_json::from_slice(replay_bytes).map_err(|_| LocalOpenError::IdentityPreparation)?;
    let replay_fields = replay
        .as_object()
        .ok_or(LocalOpenError::IdentityPreparation)?;
    if replay_fields.len() != 5
        || replay["schema_version"] != 1
        || replay["config_sha256"] != actual_digest
        || replay["binding_sha256"]
            .as_str()
            .is_none_or(|v| v.len() != 64)
        || !replay["fingerprint"].is_object()
    {
        return Err(LocalOpenError::IdentityPreparation);
    }
    let launch = replay["options"]
        .as_object()
        .ok_or(LocalOpenError::IdentityPreparation)?;
    let sdk_env = launch
        .get("sdk_env")
        .and_then(serde_json::Value::as_object)
        .ok_or(LocalOpenError::IdentityPreparation)?;
    if launch.len() != 5
        || !sdk_env.contains_key("CAMOU_CONFIG_1")
        || !sdk_env.contains_key("CAMOU_PREFS_1")
        || sdk_env.iter().any(|(key, value)| {
            let suffix = key
                .strip_prefix("CAMOU_CONFIG_")
                .or_else(|| key.strip_prefix("CAMOU_PREFS_"));
            suffix.is_none_or(|s| {
                s.is_empty() || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit())
            }) || !value.is_string()
        })
    {
        return Err(LocalOpenError::IdentityPreparation);
    }
    let value: serde_json::Value =
        serde_json::from_slice(config_bytes).map_err(|_| LocalOpenError::IdentityPreparation)?;
    if !value.is_object() {
        return Err(LocalOpenError::IdentityPreparation);
    }

    let destination = folder.join(CONFIG);
    match fs::symlink_metadata(&destination) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(LocalOpenError::IdentityPreparation),
    }
    let rendering_policy = folder.join(RENDER_POLICY);
    // Pin SDK native defaults or the SDK canvas mask for every new identity;
    // absence of this file means a historical profile's old launch prefs.
    // Commit this file first: an interrupted write cannot launch Firefox with
    // an SDK identity but a different rendering policy.
    let policy_bytes = if canvas_noise {
        MASKED_RENDER_POLICY
    } else {
        NATIVE_RENDER_POLICY
    };
    let already_persisted = match fs::symlink_metadata(&rendering_policy) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            // A crash after the first atomic file, before CONFIG, is a safe
            // retry only when the exact policy bytes still match. Never
            // replace or silently switch a policy that was already written.
            fs::read(&rendering_policy).map_err(|_| LocalOpenError::IdentityPreparation)?
                == policy_bytes
        }
        _ => return Err(LocalOpenError::IdentityPreparation),
    };
    if !already_persisted {
        let mut temporary = tempfile::NamedTempFile::new_in(folder)
            .map_err(|_| LocalOpenError::IdentityPreparation)?;
        temporary
            .write_all(policy_bytes)
            .map_err(|_| LocalOpenError::IdentityPreparation)?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|_| LocalOpenError::IdentityPreparation)?;
        temporary
            .persist_noclobber(&rendering_policy)
            .map_err(|_| LocalOpenError::IdentityPreparation)?;
    }
    // Persist the SDK's sanitized, host-bound replay BEFORE CONFIG, which
    // remains the last-write identity commit marker. No inherited env or
    // proxy credentials may enter this durable profile snapshot.
    let replay_destination = folder.join(SDK_REPLAY);
    let replay_already_persisted = match fs::symlink_metadata(&replay_destination) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            fs::read(&replay_destination).map_err(|_| LocalOpenError::IdentityPreparation)?
                == replay_bytes
        }
        _ => return Err(LocalOpenError::IdentityPreparation),
    };
    if !replay_already_persisted {
        let mut temporary = tempfile::NamedTempFile::new_in(folder)
            .map_err(|_| LocalOpenError::IdentityPreparation)?;
        temporary
            .write_all(replay_bytes)
            .map_err(|_| LocalOpenError::IdentityPreparation)?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|_| LocalOpenError::IdentityPreparation)?;
        temporary
            .persist_noclobber(&replay_destination)
            .map_err(|_| LocalOpenError::IdentityPreparation)?;
    }
    let mut temporary =
        tempfile::NamedTempFile::new_in(folder).map_err(|_| LocalOpenError::IdentityPreparation)?;
    temporary
        .write_all(config_bytes)
        .map_err(|_| LocalOpenError::IdentityPreparation)?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|_| LocalOpenError::IdentityPreparation)?;
    temporary
        .persist_noclobber(&destination)
        .map_err(|_| LocalOpenError::IdentityPreparation)?;
    Ok(())
}

fn run_python_with_executable(
    executable: &Path,
    runtime_root: &Path,
    folder: &Path,
    action: &str,
    before_launch: Option<BeforeLaunch>,
) -> Result<NativeBrowserCompletion, LocalOpenError> {
    run_python_with_input(
        executable,
        runtime_root,
        folder,
        action,
        before_launch,
        None,
        None,
        false,
    )
}

// Official Playwright close confirmation can precede a driver teardown error.
// The native Firefox OS file lock still has to be independently released by
// Rust before the caller treats this as a safe post-close filesystem state.
fn adapter_completed_after_native_close(
    action: &str,
    process_success: bool,
    close_seen: bool,
) -> bool {
    process_success || (action == "--local-open" && close_seen)
}

fn classify_native_browser_completion(
    action: &str,
    browser_ready: bool,
    process_success: bool,
    native_close_seen: bool,
    native_writer_released: bool,
    native_writer_seen_before_ready: bool,
    native_writer_absent: Option<bool>,
) -> NativeBrowserCompletion {
    if native_writer_released {
        return NativeBrowserCompletion::NativeWriterReleased;
    }
    if browser_ready {
        return if adapter_completed_after_native_close(action, process_success, native_close_seen) {
            NativeBrowserCompletion::SdkClosed
        } else {
            NativeBrowserCompletion::CloseUnconfirmed
        };
    }
    if action == "--local-open" {
        return match native_writer_absent {
            // The native Firefox writer ran and is now absent, but the SDK
            // never confirmed BrowserReady. Keep this distinct from both a
            // failed spawn and a post-Ready unconfirmed final Close: neither
            // is permission for cloud Sync without a current-run witness.
            Some(true) if native_writer_seen_before_ready => {
                NativeBrowserCompletion::PreReadyWriterExited
            }
            Some(true) => NativeBrowserCompletion::LaunchFailed,
            _ => NativeBrowserCompletion::LaunchUnconfirmed,
        };
    }
    NativeBrowserCompletion::CloseUnconfirmed
}

#[cfg(windows)]
fn native_adapter_shutdown_allowed(
    browser_ready: bool,
    writer_was_observed: bool,
    no_writer_for: Option<Duration>,
) -> bool {
    browser_ready
        && writer_was_observed
        && no_writer_for.is_some_and(|elapsed| elapsed >= Duration::from_secs(2))
}

// A process exiting just before termination is a normal SDK completion,
// not evidence that the native fallback stopped it. Failed termination of a
// still-running adapter must never turn into a synthetic close receipt.
#[cfg(windows)]
fn stop_stuck_native_adapter(
    child: &mut std::process::Child,
) -> Result<(std::process::ExitStatus, bool), LocalOpenError> {
    if let Some(status) = child
        .try_wait()
        .map_err(|_| LocalOpenError::RuntimeUnavailable)?
    {
        return Ok((status, false));
    }
    match child.kill() {
        Ok(()) => {
            let status = child
                .wait()
                .map_err(|_| LocalOpenError::RuntimeUnavailable)?;
            Ok((status, true))
        }
        Err(_) => match child
            .try_wait()
            .map_err(|_| LocalOpenError::RuntimeUnavailable)?
        {
            Some(status) => Ok((status, false)),
            None => child
                .wait()
                .map(|status| (status, false))
                .map_err(|_| LocalOpenError::RuntimeUnavailable),
        },
    }
}

// Persistent BrowserContext.close may be lost when Firefox has already exited.
// The existing OS file-lock proof determines whether native bytes are safe;
// no browser PID, window, or Firefox close command is used. Once the verified
// READY native writer is gone, stop only our stuck Python adapter child.
#[cfg(windows)]
fn await_adapter_or_native_release(
    child: &mut std::process::Child,
    folder: &Path,
    browser_ready: &AtomicBool,
    startup_proof_timeout: Duration,
    current_run_reset: &AtomicBool,
) -> Result<(std::process::ExitStatus, bool, bool), LocalOpenError> {
    let proof_started = Instant::now();
    let mut writer_was_observed = false;
    let mut writer_seen_before_ready = false;
    let mut released_since: Option<Instant> = None;
    loop {
        // An OS query failure is not evidence that this child exited: wait
        // using the same owned process handle instead of detaching a launcher.
        let state = match child.try_wait() {
            Ok(state) => state,
            Err(_) => Some(
                child
                    .wait()
                    .map_err(|_| LocalOpenError::RuntimeUnavailable)?,
            ),
        };
        if let Some(status) = state {
            return Ok((status, false, writer_seen_before_ready));
        }
        let ready = browser_ready.load(Ordering::Acquire);
        if ready {
            match crate::browser_execution::browser_writer_locks_absent_at(folder) {
                Ok(false) => {
                    writer_was_observed = true;
                    // Only Rust observes Firefox's existing on-disk checkpoint,
                    // while the actual Windows native writer is still active.
                    if crate::close_witness::live_run_checkpoint_reset(folder) {
                        current_run_reset.store(true, Ordering::Release);
                    }
                    released_since = None;
                }
                Ok(true) if writer_was_observed => {
                    let since = released_since.get_or_insert_with(Instant::now);
                    if native_adapter_shutdown_allowed(
                        ready,
                        writer_was_observed,
                        Some(since.elapsed()),
                    ) {
                        // Firefox already released the Windows writer lock.
                        // Never terminate or close the browser process here.
                        return stop_stuck_native_adapter(child)
                            .map(|(status, stopped)| (status, stopped, writer_seen_before_ready));
                    }
                }
                // An unreadable lock cannot certify native release. Continue
                // owning the profile while Python might still launch Firefox.
                Err(_) => released_since = None,
                _ => released_since = None,
            }
        } else if matches!(
            crate::browser_execution::browser_writer_locks_absent_at(folder),
            Ok(false)
        ) {
            // Reuse the existing OS file-handle observation during startup.
            // Do not let this pre-Ready sighting authorize adapter shutdown,
            // a clean-close receipt, or an automatic cloud Save.
            writer_seen_before_ready = true;
        }
        // The child inherited its OWN Windows share-deny launch admission at
        // CreateProcess. It survives parent death and prevents another
        // Open/Sync/Restore. Only with this independent OS witness can the
        // foreground request return promptly while startup remains uncertain.
        if (!ready || !writer_was_observed) && proof_started.elapsed() >= startup_proof_timeout {
            eprintln!(
                "BRIDGE_LOCAL_STARTUP_UNCONFIRMED;NEXT_SAFE_STEP=RETAIN_NATIVE_PROFILE_OWNER"
            );
            // Report a pending, not a failed, native startup. This is
            // observable diagnostics only: it cannot release either OS lock
            // or authorize a cloud Save while the adapter may still launch.
            report::record_current(
                Stage::CamouhostLaunch,
                Outcome::Unconfirmed,
                Cloud::Unknown,
                Cause::RuntimeTimeout,
                u64::try_from(proof_started.elapsed().as_millis())
                    .unwrap_or(u64::MAX)
                    .min(86_400_000),
            );
            return Err(LocalOpenError::LaunchConfirmation);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[allow(clippy::too_many_arguments)]
fn run_python_with_input(
    executable: &Path,
    runtime_root: &Path,
    folder: &Path,
    action: &str,
    before_launch: Option<BeforeLaunch>,
    mut ready_observation: Option<NativeReadyObservation>,
    stdin_payload: Option<&[u8]>,
    generate_identity: bool,
) -> Result<NativeBrowserCompletion, LocalOpenError> {
    // Delivery health is supplied by the composition owner as a one-shot
    // callback. Local Open knows only when the native runtime is launched and
    // when the official Playwright Ready event arrives.
    let mut health_confirmation = before_launch
        .map(|before| before().map_err(|_| LocalOpenError::LaunchConfirmation))
        .transpose()?
        .flatten();
    let health_required = health_confirmation.is_some();
    let (health_result_tx, health_result_rx) = std::sync::mpsc::channel();
    // First DRAFT identity uses the same bounded diagnostic pipe, not
    // stdout: stdout is an inherited kernel-only launch gate on Windows.
    let (identity_tx, identity_rx) = std::sync::mpsc::sync_channel(1);
    let native_close_seen = Arc::new(AtomicBool::new(false));
    let close_seen_by_reader = Arc::clone(&native_close_seen);
    let native_ready_seen = Arc::new(AtomicBool::new(false));
    let ready_seen_by_reader = Arc::clone(&native_ready_seen);

    let native_started = Instant::now();
    let native_started_wall = SystemTime::now();
    let current_run_reset = AtomicBool::new(false);
    let mut child = crate::windows_native::background_command(executable)
        .arg("-B")
        .arg(runtime_root.join(ENTRYPOINT))
        .arg(action)
        .arg(folder)
        .current_dir(runtime_root)
        // The SDK may spawn more embedded Python processes while opening
        // Firefox. Keep their imports from creating mutable __pycache__ files
        // inside the exact integrity-pinned runtime as well.
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("CAMOUHOST_RUNTIME_LOCK", runtime_root.join(LOCK))
        .env("CAMOUHOST_EXECUTION_MODE", "user-native")
        .env("CAMOUHOST_HEADLESS_MODE", "false")
        .stdin(if stdin_payload.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout({
            #[cfg(windows)]
            {
                crate::local_profile::native_child_launch_guard_stdout(folder)
                    .map_err(|_| LocalOpenError::RuntimeUnavailable)?
            }
            #[cfg(not(windows))]
            {
                Stdio::null()
            }
        })
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| LocalOpenError::RuntimeUnavailable)?;
    let mut stdin = child.stdin.take();
    if let Some(payload) = stdin_payload {
        let written = stdin
            .as_mut()
            .is_some_and(|stream| stream.write_all(payload).is_ok());
        if !written {
            // A partial request might already have reached the launcher.
            // Do not detach or kill an adapter that could own a live browser.
            drop(stdin);
            child
                .wait()
                .map_err(|_| LocalOpenError::RuntimeUnavailable)?;
            return Err(LocalOpenError::RuntimeUnavailable);
        }
    }
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            drop(stdin);
            child
                .wait()
                .map_err(|_| LocalOpenError::RuntimeUnavailable)?;
            return Err(LocalOpenError::RuntimeUnavailable);
        }
    };
    let diagnostics = std::thread::spawn(move || {
        let mut native_ready_observed = false;
        let mut first_identity_sender = Some(identity_tx);
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if generate_identity {
                if let Some(payload) = line.strip_prefix(CAMOUHOST_IDENTITY_EVENT_PREFIX) {
                    if let Some(sender) = first_identity_sender.take() {
                        // Enforce the old stdout IPC size bound on stderr.
                        if payload.len() <= (MAX_CONFIG_BYTES * 8) as usize {
                            let mut message = payload.as_bytes().to_vec();
                            message.push(b'\n');
                            let _ = sender.send(message);
                        }
                    }
                    continue;
                }
            }
            if line == CAMOUHOST_LAUNCH_READY_EVENT && !native_ready_observed {
                native_ready_observed = true;
                ready_seen_by_reader.store(true, Ordering::Release);
                if let Some(observe) = ready_observation.take() {
                    observe();
                }
                let duration = u64::try_from(native_started.elapsed().as_millis())
                    .unwrap_or(u64::MAX)
                    .min(86_400_000);
                report::record_current(
                    Stage::BrowserReady,
                    Outcome::Observed,
                    Cloud::Unknown,
                    Cause::None,
                    duration,
                );
            }
            if line == CAMOUHOST_NATIVE_CLOSE_EVENT {
                close_seen_by_reader.store(true, Ordering::Release);
            }
            // Consume only the exact SDK/Playwright context-ready milestone.
            // Option::take makes confirmation one-shot even if stderr repeats it.
            if let Some(confirmed) = observe_runtime_ready_line(&line, &mut health_confirmation) {
                let _ = health_result_tx.send(confirmed);
            }
            // Release builds must retain the exact safe phase/category. Never
            // persist or forward arbitrary Python/SDK stderr or profile bytes.
            if let Some((stage, outcome, cause)) = classify_camouhost_diagnostic(&line) {
                let duration = u64::try_from(native_started.elapsed().as_millis())
                    .unwrap_or(u64::MAX)
                    .min(86_400_000);
                report::record_current(stage, outcome, Cloud::Unknown, cause, duration);
            }
        }
    });
    if generate_identity {
        // One bounded SDK result, persisted by the Rust file owner before
        // Camoufox begins launching. Fail closed on a partial IPC exchange.
        let persisted = (|| -> Result<(), LocalOpenError> {
            let line = identity_rx
                .recv_timeout(Duration::from_secs(120))
                .map_err(|_| LocalOpenError::IdentityPreparation)?;
            persist_sdk_identity(folder, &line)?;
            stdin
                .as_mut()
                .ok_or(LocalOpenError::IdentityPreparation)?
                .write_all(IDENTITY_ACK)
                .map_err(|_| LocalOpenError::IdentityPreparation)
        })();
        if let Err(error) = persisted {
            drop(stdin);
            // The independent inherited Windows gate survives this error.
            // Without our exact ACK, this Camouhost never reaches SDK launch.
            return Err(error);
        }
    }
    drop(stdin);
    #[cfg(windows)]
    let (completed, native_adapter_released, writer_seen_before_ready) = if action == "--local-open"
    {
        await_adapter_or_native_release(
            &mut child,
            folder,
            &native_ready_seen,
            NATIVE_STARTUP_PROOF_TIMEOUT,
            &current_run_reset,
        )?
    } else {
        (
            child
                .wait()
                .map_err(|_| LocalOpenError::RuntimeUnavailable)?,
            false,
            false,
        )
    };
    #[cfg(not(windows))]
    let (completed, native_adapter_released, writer_seen_before_ready) = (
        child
            .wait()
            .map_err(|_| LocalOpenError::RuntimeUnavailable)?,
        false,
        false,
    );
    if !native_adapter_released {
        let _ = diagnostics.join();
    }
    // The stderr reader must not block Open on an abandoned driver pipe
    // after the existing OS proof has already allowed adapter shutdown.
    if health_required && !matches!(health_result_rx.try_recv(), Ok(true)) {
        return Err(LocalOpenError::LaunchConfirmation);
    }
    let browser_ready = native_ready_seen.load(Ordering::Acquire);
    let native_writer_absent = if action == "--local-open" && !browser_ready {
        Some(matches!(
            crate::browser_execution::browser_writer_locks_absent_at(folder),
            Ok(true)
        ))
    } else {
        None
    };
    let completion = classify_native_browser_completion(
        action,
        browser_ready,
        completed.success(),
        native_close_seen.load(Ordering::Acquire),
        native_adapter_released,
        writer_seen_before_ready,
        native_writer_absent,
    );
    if action != "--local-open"
        || !matches!(
            completion,
            NativeBrowserCompletion::SdkClosed | NativeBrowserCompletion::NativeWriterReleased
        )
    {
        return Ok(completion);
    }
    // A crashed Firefox produces the same SDK close event, Python exit=0,
    // and released parent.lock as a graceful user Close. The sole Rust owner
    // must independently prove an actual Firefox final state from THIS run.
    let writer_released = (0..20).any(|attempt| {
        match crate::browser_execution::browser_writer_locks_absent_at(folder) {
            Ok(true) => true,
            _ if attempt < 19 => {
                std::thread::sleep(Duration::from_millis(50));
                false
            }
            _ => false,
        }
    });
    if !writer_released {
        return Ok(NativeBrowserCompletion::CloseUnconfirmed);
    }
    Ok(
        match crate::close_witness::verify_final_close(
            folder,
            native_started_wall,
            current_run_reset.load(Ordering::Acquire),
        ) {
            crate::close_witness::CloseWitness::Clean => completion,
            crate::close_witness::CloseWitness::RecoveryRequired => {
                NativeBrowserCompletion::RecoveryRequired
            }
            crate::close_witness::CloseWitness::Unconfirmed => {
                NativeBrowserCompletion::CloseUnconfirmed
            }
        },
    )
}

fn mark_local_unsynced(folder: &Path) -> Result<(), LocalOpenError> {
    // This is NOT a cloud Save receipt. Persist the existing pending-sync
    // marker before user bytes can change. The same existing Sync operation
    // owns retries; this marker adds no service or parallel retry state.
    let file = folder.join(LOCAL_UNSYNCED);
    match OpenOptions::new().create_new(true).write(true).open(&file) {
        Ok(mut stream) => {
            stream
                .write_all(LOCAL_UNSYNCED_CONTENT)
                .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
            stream
                .sync_all()
                .map_err(|_| LocalOpenError::InvalidLocalWorkspace)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let metadata =
                fs::symlink_metadata(&file).map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.len() != LOCAL_UNSYNCED_CONTENT.len() as u64
                || fs::read(&file).map_err(|_| LocalOpenError::InvalidLocalWorkspace)?
                    != LOCAL_UNSYNCED_CONTENT
            {
                return Err(LocalOpenError::InvalidLocalWorkspace);
            }
            Ok(())
        }
        Err(_) => Err(LocalOpenError::InvalidLocalWorkspace),
    }
}

pub fn open(
    root: &MaterializationRoot,
    intent: &InitialProfileOpen,
    device: &DeviceId,
    runtime_root: &Path,
) -> Result<(), LocalOpenError> {
    open_with_before_launch(root, intent, device, runtime_root, None)
}

pub(crate) fn open_with_before_launch(
    root: &MaterializationRoot,
    intent: &InitialProfileOpen,
    device: &DeviceId,
    runtime_root: &Path,
    before_launch: Option<BeforeLaunch>,
) -> Result<(), LocalOpenError> {
    open_with_before_launch_and_after_close(
        root,
        intent,
        device,
        runtime_root,
        before_launch,
        None,
        None,
        |_| {},
    )
}

/// Local Firefox admission is independent of cloud Sync admission.
/// The Bridge writer and inherited Windows launch handle exclude concurrent
/// browser writers. Cloud Sync uses its own exclusive sync admission, but
/// only touches browser bytes under the existing Bridge writer and native
/// lock checks. No cloud wait may hold the local browser's startup gate.
/// The callback must not report Saved until D1 confirms exact CURRENT.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open_with_before_launch_and_after_close(
    root: &MaterializationRoot,
    intent: &InitialProfileOpen,
    device: &DeviceId,
    runtime_root: &Path,
    before_launch: Option<BeforeLaunch>,
    ready_observation: Option<NativeReadyObservation>,
    expected_current: Option<&OpenCurrentAuthority>,
    after_close: impl FnOnce(Result<(), LocalOpenError>),
) -> Result<(), LocalOpenError> {
    let local_started = Instant::now();
    let workspace = prepare_local_workspace(root, intent)?;
    // Shipping composition holds the operation admission through Open and
    // final Save. This native owner must not acquire it a second time.
    // The browser writer lock remains independent and covers native files.
    let result = open_under_profile_admission(
        root,
        intent,
        device,
        runtime_root,
        before_launch,
        ready_observation,
        workspace,
        local_started,
        expected_current,
    );
    after_close(result);
    result
}

#[allow(clippy::too_many_arguments)]
fn open_under_profile_admission(
    root: &MaterializationRoot,
    intent: &InitialProfileOpen,
    device: &DeviceId,
    runtime_root: &Path,
    before_launch: Option<BeforeLaunch>,
    ready_observation: Option<NativeReadyObservation>,
    workspace: crate::local_profile::GenerationWorkspace,
    local_started: Instant,
    expected_current: Option<&OpenCurrentAuthority>,
) -> Result<(), LocalOpenError> {
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?
        .as_millis();
    let epoch = u64::try_from(epoch).map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
    let writer = BridgeWorkspaceLock::acquire_or_recover_interrupted(&workspace, device, epoch)
        .map_err(|error| {
            if error == LocalProfileError::LockBusy {
                LocalOpenError::ProfileBusy
            } else {
                LocalOpenError::InvalidLocalWorkspace
            }
        })?;
    // Re-read the single existing generation marker under the acquired OS
    // writer lock. The earlier lookup is only a fast preliminary check.
    let workspace = match recheck_workspace_after_writer_admission(root, &workspace, intent) {
        Ok(current) => current,
        Err(error) => {
            // Browser has not started: never leave a synthetic stale writer
            // marker behind after a rejected launch intent.
            writer
                .release()
                .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
            return Err(error);
        }
    };
    if expected_current.is_some_and(|authority| !matches_open_current(&workspace, authority)) {
        writer
            .release()
            .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
        return Err(LocalOpenError::StaleLocalWorkspace);
    }
    // Rust owns the native Firefox file-access proof before any
    // identity materialization or browser launch.
    if !matches!(
        crate::browser_execution::browser_writer_locks_absent(&workspace),
        Ok(true)
    ) {
        return Err(LocalOpenError::ProfileBusy);
    }
    // One Python process draws a new official identity only for an empty
    // profile; existing saved SDK options go directly to native Camoufox.
    // Persist dirty evidence before Camouhost can launch Firefox. A failed
    // launch keeps this marker; only the existing verified Sync may retire it.
    if let Err(error) = mark_local_unsynced(workspace.path()) {
        if matches!(
            crate::browser_execution::browser_writer_locks_absent(&workspace),
            Ok(true)
        ) {
            writer
                .release()
                .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
        }
        return Err(error);
    }
    let local_ms = u64::try_from(local_started.elapsed().as_millis())
        .unwrap_or(u64::MAX)
        .min(86_400_000);
    report::record_current(
        Stage::CamouhostLaunch,
        Outcome::Started,
        Cloud::Unknown,
        Cause::None,
        local_ms,
    );
    let completion = match run_python(
        runtime_root,
        workspace.path(),
        "--local-open",
        before_launch,
        ready_observation,
    ) {
        Ok(completion) => completion,
        Err(error) => {
            // Pre-launch failures must not strand the durable Bridge writer.
            // Release it only after the same independent native-lock proof
            // used by the successful Close path; unknown/live writers retain it.
            if matches!(
                crate::browser_execution::browser_writer_locks_absent(&workspace),
                Ok(true)
            ) {
                writer
                    .release()
                    .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
            }
            return Err(error);
        }
    };
    match completion {
        NativeBrowserCompletion::LaunchFailed => {
            // The child exited before BrowserReady. Release the Bridge writer
            // only after a second independent native-lock absence observation.
            if !matches!(
                crate::browser_execution::browser_writer_locks_absent(&workspace),
                Ok(true)
            ) {
                return Err(LocalOpenError::LaunchConfirmation);
            }
            writer
                .release()
                .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
            return Err(LocalOpenError::BrowserLaunchFailed);
        }
        NativeBrowserCompletion::LaunchUnconfirmed => {
            // Keep the durable writer admission: Firefox may still own bytes.
            return Err(LocalOpenError::LaunchConfirmation);
        }
        NativeBrowserCompletion::PreReadyWriterExited => {
            // A pre-Ready native writer really existed. The adapter has ended
            // and the first native-lock observation found no writer; require
            // a second independent check before releasing Bridge admission.
            // Keep dirty evidence and never start Sync on this path.
            if !matches!(
                crate::browser_execution::browser_writer_locks_absent(&workspace),
                Ok(true)
            ) {
                return Err(LocalOpenError::LaunchConfirmation);
            }
            writer
                .release()
                .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
            return Err(LocalOpenError::BrowserExitedBeforeReady);
        }
        NativeBrowserCompletion::CloseUnconfirmed | NativeBrowserCompletion::RecoveryRequired => {
            // A crashed Firefox has genuinely released its kernel file handle.
            // Retain every original browser byte and .local-unsynced marker,
            // but free the Bridge admission to permit the SAME profile to
            // reopen/recover without a machine restart or manual deletion.
            if matches!(
                crate::browser_execution::browser_writer_locks_absent(&workspace),
                Ok(true)
            ) {
                writer
                    .release()
                    .map_err(|_| LocalOpenError::InvalidLocalWorkspace)?;
            }
            return Err(LocalOpenError::BrowserNotClosedCleanly);
        }
        NativeBrowserCompletion::SdkClosed | NativeBrowserCompletion::NativeWriterReleased => {}
    }
    // Firefox may release its last Windows parent.lock handle just after the
    // official Playwright close event. Read the SAME OS proof a few more times
    // rather than misreporting an already closed browser as unverified.
    let mut native_released = false;
    for attempt in 0..20 {
        match crate::browser_execution::browser_writer_locks_absent(&workspace) {
            Ok(true) => {
                native_released = true;
                break;
            }
            Ok(false) if attempt < 19 => std::thread::sleep(Duration::from_millis(50)),
            _ => break,
        }
    }
    if !native_released {
        return Err(LocalOpenError::BrowserNotClosedCleanly);
    }
    writer
        .release()
        .map_err(|_| LocalOpenError::InvalidLocalWorkspace)
}

#[cfg(test)]
mod tests {
    use super::{
        BeforeLaunch, CAMOUHOST_LAUNCH_READY_EVENT, ENTRYPOINT, LOCK, LocalOpenError,
        ReadyConfirmation, classify_camouhost_diagnostic, local_generation, mark_local_unsynced,
        observe_runtime_ready_line, open_or_create_workspace,
        recheck_workspace_after_writer_admission, run_python_with_executable,
    };
    use crate::generation_initialization::{InitialProfileOpen, InitialProfileStatus};
    use crate::user_diagnostics::report::{Cause, Outcome, Stage};
    use profile_platform_primitives::{ActorId, ProfileId, TenantId};
    use sha2::{Digest, Sha256};

    fn sdk_identity_report(config: &[u8], canvas_noise: bool) -> Vec<u8> {
        let digest = Sha256::digest(config)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let sdk_config = std::str::from_utf8(config).unwrap().trim_end();
        let replay = serde_json::json!({
            "schema_version": 1,
            "binding_sha256": "a".repeat(64),
            "config_sha256": digest,
            "fingerprint": {"screen": {"width": 1280}},
            "options": {
                "args": ["-new-tab", "about:blank#camouhost-playwright-bootstrap-v1"],
                "ignore_default_args": ["about:blank"],
                "firefox_user_prefs": {"browser.startup.page": 3},
                "headless": false,
                "sdk_env": {
                    "CAMOU_CONFIG_1": sdk_config,
                    "CAMOU_PREFS_1": "{\"browser.startup.page\":3}"
                }
            }
        });
        let replay_json = format!("{}\n", serde_json::to_string(&replay).unwrap());
        let replay_digest = Sha256::digest(replay_json.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        serde_json::to_vec(&serde_json::json!({
            "canvas_noise": canvas_noise,
            "camoufox_config_json": std::str::from_utf8(config).unwrap(),
            "fingerprint_config_sha256": digest,
            "sdk_replay_json": replay_json,
            "sdk_replay_sha256": replay_digest,
        }))
        .unwrap()
    }

    fn intent() -> InitialProfileOpen {
        InitialProfileOpen {
            tenant_id: TenantId::parse("tenant_01JLOCAL").unwrap(),
            actor_id: ActorId::parse("actor_01JLOCAL").unwrap(),
            profile_id: ProfileId::parse("profile_01JLOCAL").unwrap(),
            expected_version: 1,
            status: InitialProfileStatus::Draft,
        }
    }

    #[test]
    fn first_sdk_identity_persists_the_official_rendering_choice_without_rewriting_config() {
        let base = tempfile::tempdir().unwrap();
        let config = b"{\"navigator.userAgent\":\"test\"}\n";
        for (canvas_noise, name) in [(false, "native"), (true, "masked")] {
            let folder = base.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            let report = sdk_identity_report(config, canvas_noise);
            super::persist_sdk_identity(&folder, &report).unwrap();
            assert_eq!(std::fs::read(folder.join(super::CONFIG)).unwrap(), config);
            assert!(folder.join(super::SDK_REPLAY).is_file());
            let policy = folder.join(super::RENDER_POLICY);
            let expected_policy = if canvas_noise {
                super::MASKED_RENDER_POLICY
            } else {
                super::NATIVE_RENDER_POLICY
            };
            assert_eq!(std::fs::read(&policy).unwrap(), expected_policy);
            assert_eq!(
                super::persist_sdk_identity(&folder, &report),
                Err(LocalOpenError::IdentityPreparation),
                "existing identities cannot be replaced on retry"
            );
        }
    }

    #[test]
    fn malformed_rendering_choice_fails_before_creating_any_identity_files() {
        let base = tempfile::tempdir().unwrap();
        let report = serde_json::to_vec(&serde_json::json!({
            "canvas_noise": "not-a-boolean",
            "camoufox_config_json": "{}\n",
            "fingerprint_config_sha256": "bad",
        }))
        .unwrap();
        assert_eq!(
            super::persist_sdk_identity(base.path(), &report),
            Err(LocalOpenError::IdentityPreparation)
        );
        assert!(!base.path().join(super::CONFIG).exists());
        assert!(!base.path().join(super::RENDER_POLICY).exists());
        assert!(!base.path().join(super::SDK_REPLAY).exists());
    }

    #[test]
    fn interrupted_policy_first_write_can_resume_only_with_exact_matching_bytes() {
        let base = tempfile::tempdir().unwrap();
        let config = b"{}\n";
        let report = sdk_identity_report(config, false);
        let matching = base.path().join("matching");
        std::fs::create_dir(&matching).unwrap();
        std::fs::write(
            matching.join(super::RENDER_POLICY),
            super::NATIVE_RENDER_POLICY,
        )
        .unwrap();
        super::persist_sdk_identity(&matching, &report).unwrap();
        assert_eq!(std::fs::read(matching.join(super::CONFIG)).unwrap(), config);

        let conflicting = base.path().join("conflicting");
        std::fs::create_dir(&conflicting).unwrap();
        std::fs::write(
            conflicting.join(super::RENDER_POLICY),
            super::MASKED_RENDER_POLICY,
        )
        .unwrap();
        assert_eq!(
            super::persist_sdk_identity(&conflicting, &report),
            Err(LocalOpenError::IdentityPreparation)
        );
        assert!(!conflicting.join(super::CONFIG).exists());
        assert_eq!(
            std::fs::read(conflicting.join(super::RENDER_POLICY)).unwrap(),
            super::MASKED_RENDER_POLICY
        );
        assert!(!conflicting.join(super::SDK_REPLAY).exists());
    }

    #[test]
    fn sdk_replay_rejects_untrusted_environment_even_with_a_matching_digest() {
        let base = tempfile::tempdir().unwrap();
        let report = sdk_identity_report(b"{}\n", false);
        let mut value: serde_json::Value = serde_json::from_slice(&report).unwrap();
        let mut replay: serde_json::Value =
            serde_json::from_str(value["sdk_replay_json"].as_str().unwrap()).unwrap();
        replay["options"]["sdk_env"]["SECRET_TOKEN"] = serde_json::json!("not-a-camoufox-option");
        let replay_bytes = format!("{}\n", serde_json::to_string(&replay).unwrap());
        value["sdk_replay_json"] = serde_json::json!(replay_bytes);
        value["sdk_replay_sha256"] = serde_json::json!(
            Sha256::digest(replay_bytes.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let malicious = serde_json::to_vec(&value).unwrap();
        assert_eq!(
            super::persist_sdk_identity(base.path(), &malicious),
            Err(LocalOpenError::IdentityPreparation)
        );
        assert!(!base.path().join(super::CONFIG).exists());
        assert!(!base.path().join(super::SDK_REPLAY).exists());
        assert!(!base.path().join(super::RENDER_POLICY).exists());
    }

    #[test]
    fn sdk_replay_digest_tamper_fails_before_any_profile_identity_write() {
        let base = tempfile::tempdir().unwrap();
        let report = sdk_identity_report(b"{}\n", true);
        let mut value: serde_json::Value = serde_json::from_slice(&report).unwrap();
        value["sdk_replay_sha256"] = serde_json::json!("0".repeat(64));
        assert_eq!(
            super::persist_sdk_identity(base.path(), &serde_json::to_vec(&value).unwrap()),
            Err(LocalOpenError::IdentityPreparation)
        );
        assert!(!base.path().join(super::CONFIG).exists());
        assert!(!base.path().join(super::SDK_REPLAY).exists());
        assert!(!base.path().join(super::RENDER_POLICY).exists());
    }

    #[test]
    fn sdk_replay_cache_first_crash_retry_requires_exact_bytes() {
        let base = tempfile::tempdir().unwrap();
        let report = sdk_identity_report(b"{}\n", false);
        let value: serde_json::Value = serde_json::from_slice(&report).unwrap();
        let replay = value["sdk_replay_json"].as_str().unwrap();
        std::fs::write(
            base.path().join(super::RENDER_POLICY),
            super::NATIVE_RENDER_POLICY,
        )
        .unwrap();
        std::fs::write(base.path().join(super::SDK_REPLAY), replay).unwrap();
        super::persist_sdk_identity(base.path(), &report).unwrap();
        assert_eq!(
            std::fs::read(base.path().join(super::CONFIG)).unwrap(),
            b"{}\n"
        );
    }

    #[test]
    fn installed_camouhost_diagnostics_preserve_only_closed_phase_and_category() {
        assert_eq!(
            classify_camouhost_diagnostic(
                "camouhost_stage phase=launch step=identity_gpu_probe_timeout"
            ),
            Some((
                Stage::CamouhostGpuProbe,
                Outcome::Observed,
                Cause::RuntimeTimeout
            ))
        );
        assert_eq!(
            classify_camouhost_diagnostic(
                "camouhost_stage phase=launch step=identity_gpu_retry_timeout"
            ),
            Some((
                Stage::CamouhostGpuRetry,
                Outcome::Observed,
                Cause::RuntimeTimeout
            ))
        );
        for (step, stage, outcome) in [
            (
                "identity_fpgen_started",
                Stage::CamouhostFpgen,
                Outcome::Started,
            ),
            (
                "identity_fpgen_ready",
                Stage::CamouhostFpgen,
                Outcome::Succeeded,
            ),
            (
                "identity_gpu_probe_started",
                Stage::CamouhostGpuProbe,
                Outcome::Started,
            ),
            (
                "identity_gpu_probe_native_ready",
                Stage::CamouhostGpuProbe,
                Outcome::Succeeded,
            ),
            (
                "identity_gpu_retry_started",
                Stage::CamouhostGpuRetry,
                Outcome::Started,
            ),
            (
                "identity_gpu_retry_native_ready",
                Stage::CamouhostGpuRetry,
                Outcome::Succeeded,
            ),
            (
                "identity_gpu_fallback_started",
                Stage::CamouhostGpuFallback,
                Outcome::Started,
            ),
            (
                "identity_gpu_fallback_ready",
                Stage::CamouhostGpuFallback,
                Outcome::Succeeded,
            ),
        ] {
            assert_eq!(
                classify_camouhost_diagnostic(&format!("camouhost_stage phase=launch step={step}")),
                Some((stage, outcome, Cause::None)),
            );
        }
        assert_eq!(
            classify_camouhost_diagnostic("camouhost_stage phase=launch step=identity_requested"),
            Some((Stage::CamouhostIdentity, Outcome::Started, Cause::None))
        );
        assert_eq!(
            classify_camouhost_diagnostic("camouhost_stage phase=launch step=options_ready"),
            Some((Stage::CamouhostOptionsReady, Outcome::Observed, Cause::None))
        );
        assert_eq!(
            classify_camouhost_diagnostic("camouhost_stage phase=launch step=sdk_enter"),
            Some((Stage::CamouhostSdkEnter, Outcome::Observed, Cause::None))
        );
        assert_eq!(
            classify_camouhost_diagnostic("camouhost_stage phase=launch step=browser_entered"),
            Some((
                Stage::CamouhostBrowserEntered,
                Outcome::Observed,
                Cause::None
            ))
        );
        for (category, cause) in [
            ("dependency", Cause::RuntimeDependency),
            ("contract", Cause::RuntimeContract),
            ("timeout", Cause::RuntimeTimeout),
            ("io", Cause::RuntimeIo),
            ("browser_closed", Cause::RuntimeClosed),
            ("unexpected", Cause::RuntimeUnexpected),
        ] {
            assert_eq!(
                classify_camouhost_diagnostic(&format!(
                    "camouhost_failure phase=launch category={category}"
                )),
                Some((Stage::CamouhostLaunch, Outcome::Failed, cause))
            );
        }
        assert_eq!(
            classify_camouhost_diagnostic("camouhost_failure phase=startup category=dependency"),
            Some((
                Stage::CamouhostStartup,
                Outcome::Failed,
                Cause::RuntimeDependency
            ))
        );
        assert_eq!(
            classify_camouhost_diagnostic("camouhost_failure phase=identity category=unexpected"),
            Some((
                Stage::CamouhostIdentity,
                Outcome::Failed,
                Cause::RuntimeUnexpected
            ))
        );
        assert_eq!(
            classify_camouhost_diagnostic("camouhost_failure phase=close category=browser_closed"),
            Some((Stage::BrowserClosed, Outcome::Failed, Cause::RuntimeClosed))
        );
        for untrusted in [
            "camouhost_failure phase=launch category=contract secret=password",
            "camouhost_failure phase=launch category=contract\nprofile-path",
            "camouhost_failure phase=launch category=secret",
            "camouhost_failure phase=identity category=unexpected profile=C:\\secret",
            "camouhost_failure phase=unrecognized category=timeout",
            "camouhost_stage phase=launch step=sdk_enter path=C:\\secret",
            "Traceback (most recent call last)",
            "camouhost_identity {\"camoufox_config_json\":\"secret\"}",
        ] {
            assert_eq!(classify_camouhost_diagnostic(untrusted), None);
        }
    }

    #[test]
    fn launch_and_close_failures_are_distinct_native_states() {
        use super::{NativeBrowserCompletion as Completion, classify_native_browser_completion};

        assert_eq!(
            classify_native_browser_completion(
                "--local-open",
                false,
                true,
                false,
                false,
                false,
                Some(true)
            ),
            Completion::LaunchFailed
        );
        assert_eq!(
            classify_native_browser_completion(
                "--local-open",
                false,
                false,
                false,
                false,
                true,
                Some(true)
            ),
            Completion::PreReadyWriterExited,
            "a witnessed pre-Ready native writer has its own recoverable outcome"
        );
        assert!(
            !Completion::PreReadyWriterExited.confirms_closed_profile(),
            "pre-Ready writer exit must never become a clean close/Sync receipt"
        );
        assert_eq!(
            classify_native_browser_completion(
                "--local-open",
                false,
                false,
                false,
                false,
                true,
                Some(false)
            ),
            Completion::LaunchUnconfirmed,
            "a still-live writer must not be released or marked recovered"
        );
        assert_eq!(
            classify_native_browser_completion(
                "--local-open",
                false,
                false,
                false,
                false,
                false,
                Some(false)
            ),
            Completion::LaunchUnconfirmed
        );
        assert_eq!(
            classify_native_browser_completion(
                "--local-open",
                false,
                false,
                false,
                false,
                false,
                None
            ),
            Completion::LaunchUnconfirmed
        );
        assert_eq!(
            classify_native_browser_completion(
                "--local-open",
                true,
                false,
                false,
                false,
                false,
                None
            ),
            Completion::CloseUnconfirmed
        );
        assert_eq!(
            classify_native_browser_completion(
                "--local-open",
                true,
                true,
                false,
                false,
                false,
                None
            ),
            Completion::SdkClosed
        );
        assert_eq!(
            classify_native_browser_completion(
                "--local-open",
                true,
                false,
                false,
                true,
                false,
                None
            ),
            Completion::NativeWriterReleased
        );
    }

    #[test]
    fn rust_owns_user_data_creation_and_profile_config_read()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;

        let directory = tempfile::tempdir()?;
        let folder = directory.path();
        assert!(super::ensure_user_data_directory(folder)?);
        assert!(folder.join(super::USER_DATA).is_dir());
        assert!(super::ensure_user_data_directory(folder)?);
        fs::write(
            folder.join(super::USER_DATA).join("prefs.js"),
            b"native browser state",
        )?;
        assert!(!super::ensure_user_data_directory(folder)?);

        let config = b"{\"fingerprint\":\"test\"}\n";
        fs::write(folder.join(super::CONFIG), config)?;
        assert_eq!(
            super::read_profile_config(folder)?,
            String::from_utf8(config.to_vec())?
        );
        Ok(())
    }

    #[test]
    fn identity_generation_requires_empty_user_data() -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;

        let directory = tempfile::tempdir()?;
        let folder = directory.path();
        assert_eq!(super::require_empty_user_data(folder), Ok(()));
        fs::write(
            folder.join(super::USER_DATA).join("prefs.js"),
            b"existing browser state",
        )?;
        assert_eq!(
            super::require_empty_user_data(folder),
            Err(LocalOpenError::IdentityPreparation)
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn native_adapter_release_requires_ready_writer_and_stable_absence() {
        use super::{Duration, native_adapter_shutdown_allowed};
        let quiet = Some(Duration::from_secs(3));
        assert!(!native_adapter_shutdown_allowed(false, true, quiet));
        assert!(!native_adapter_shutdown_allowed(true, false, quiet));
        assert!(!native_adapter_shutdown_allowed(
            true,
            true,
            Some(Duration::from_millis(1999)),
        ));
        assert!(!native_adapter_shutdown_allowed(true, true, None));
        assert!(native_adapter_shutdown_allowed(
            true,
            true,
            Some(Duration::from_secs(2)),
        ));
    }

    // Exercise the actual Windows child-process boundary, not just a boolean
    // predicate. This filtered test binary is the stand-in for a stuck Python
    // adapter; its sleep is enabled only in a separately spawned child.
    #[cfg(windows)]
    #[test]
    fn native_adapter_child_fixture() {
        if let Ok(delay_ms) = std::env::var("PROFILE_BRIDGE_TEST_CHILD_SLEEP_MS") {
            let delay_ms: u64 = delay_ms.parse().expect("test child delay");
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
        if let Some(root) = std::env::var_os("PROFILE_BRIDGE_TEST_CHILD_LATE_WRITER_ROOT") {
            // A separate native Windows process acquires the real Firefox
            // parent.lock AFTER the initial startup-proof diagnostic deadline.
            std::thread::sleep(std::time::Duration::from_millis(250));
            let writer = hold_native_writer_lock(std::path::Path::new(&root))
                .expect("late native Firefox writer must acquire the OS handle");
            std::thread::sleep(std::time::Duration::from_millis(800));
            drop(writer);
        }
    }

    #[cfg(windows)]
    fn spawn_native_adapter_fixture(
        delay_ms: u64,
    ) -> Result<std::process::Child, Box<dyn std::error::Error>> {
        use std::process::{Command, Stdio};

        Ok(Command::new(std::env::current_exe()?)
            .arg("native_adapter_child_fixture")
            .env("PROFILE_BRIDGE_TEST_CHILD_SLEEP_MS", delay_ms.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?)
    }

    #[cfg(windows)]
    fn hold_native_writer_lock(
        folder: &std::path::Path,
    ) -> Result<std::fs::File, Box<dyn std::error::Error>> {
        use std::fs::{self, OpenOptions};
        use std::os::windows::fs::OpenOptionsExt;

        let browser_data = folder.join("user_data");
        fs::create_dir_all(&browser_data)?;
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .share_mode(0)
            .open(browser_data.join("parent.lock"))?;
        assert!(!crate::browser_execution::browser_writer_locks_absent_at(
            folder
        )?);
        Ok(lock)
    }

    #[cfg(windows)]
    #[test]
    fn native_adapter_release_ends_only_stuck_child_after_real_windows_lock_release()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};

        let root = tempfile::tempdir()?;
        let writer = hold_native_writer_lock(root.path())?;
        let mut child = spawn_native_adapter_fixture(10_000)?;
        let ready = AtomicBool::new(true);
        let released = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            drop(writer);
        });
        let started = Instant::now();
        let (status, adapter_stopped, pre_ready_writer_seen) =
            super::await_adapter_or_native_release(
                &mut child,
                root.path(),
                &ready,
                Duration::from_secs(30),
                &std::sync::atomic::AtomicBool::new(false),
            )?;
        released.join().expect("native writer release thread");
        assert!(
            adapter_stopped,
            "only the proven released adapter may be stopped"
        );
        assert!(!status.success(), "the sleeping adapter was terminated");
        assert!(started.elapsed() >= Duration::from_secs(2));
        assert!(!pre_ready_writer_seen);
        assert!(crate::browser_execution::browser_writer_locks_absent_at(
            root.path()
        )?);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn native_adapter_release_never_stops_child_without_complete_writer_proof()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::AtomicBool;
        use std::time::Duration;

        let root = tempfile::tempdir()?;
        let writer = hold_native_writer_lock(root.path())?;
        let mut child = spawn_native_adapter_fixture(400)?;
        let ready = AtomicBool::new(true);
        let (status, stopped, pre_ready_writer_seen) = super::await_adapter_or_native_release(
            &mut child,
            root.path(),
            &ready,
            Duration::from_secs(30),
            &std::sync::atomic::AtomicBool::new(false),
        )?;
        assert!(
            status.success(),
            "live writer requires natural child completion"
        );
        assert!(
            !stopped,
            "an active Firefox writer must never authorize stop"
        );
        assert!(!pre_ready_writer_seen);

        let mut child = spawn_native_adapter_fixture(400)?;
        let ready = AtomicBool::new(false);
        let (status, stopped, pre_ready_writer_seen) = super::await_adapter_or_native_release(
            &mut child,
            root.path(),
            &ready,
            Duration::from_secs(30),
            &std::sync::atomic::AtomicBool::new(false),
        )?;
        assert!(status.success());
        assert!(!stopped, "missing READY must not authorize stop");
        assert!(
            pre_ready_writer_seen,
            "pre-Ready native lock must be observed"
        );
        drop(writer);

        let mut child = spawn_native_adapter_fixture(400)?;
        let ready = AtomicBool::new(true);
        let (status, stopped, pre_ready_writer_seen) = super::await_adapter_or_native_release(
            &mut child,
            root.path(),
            &ready,
            Duration::from_secs(30),
            &std::sync::atomic::AtomicBool::new(false),
        )?;
        assert!(status.success());
        assert!(!stopped, "unobserved writer must not authorize stop");
        assert!(!pre_ready_writer_seen);
        Ok(())
    }

    // Physical OS-kill test: native Rust Bridge owns a child's inherited
    // share-deny handle, then is forcibly terminated BEFORE Firefox acquires
    // its parent.lock. The grandchild must still block Open/Sync/Restore.
    #[cfg(windows)]
    #[test]
    fn native_launch_parent_crash_fixture() {
        let Some(root) = std::env::var_os("PROFILE_BRIDGE_TEST_NATIVE_PARENT_CRASH_ROOT") else {
            return;
        };
        use std::process::{Command, Stdio};
        let path = std::path::Path::new(&root);
        let launch_guard = crate::local_profile::native_child_launch_guard_stdout(path)
            .expect("acquire native share-deny guard");
        let _child = Command::new(std::env::current_exe().expect("test executable"))
            .arg("native_adapter_child_fixture")
            .env("PROFILE_BRIDGE_TEST_CHILD_SLEEP_MS", "6000")
            .stdin(Stdio::null())
            .stdout(launch_guard)
            .stderr(Stdio::null())
            .spawn()
            .expect("launch isolated Python stand-in holding inherited OS guard");
        std::fs::write(
            path.parent()
                .expect("profile folder")
                .join(".native-parent-ready"),
            b"child_launched",
        )
        .expect("published parent fixture readiness");
        std::thread::sleep(std::time::Duration::from_secs(15));
    }

    #[cfg(windows)]
    #[test]
    fn os_kill_bridge_parent_keeps_native_child_launch_gate_until_child_exits()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::local_profile::{
            BridgeWorkspaceLock, ClosedSyncAdmission, DeliveryActivationGuard, MaterializationRoot,
        };
        use profile_platform_primitives::DeviceId;
        use std::fs;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let directory = tempfile::tempdir()?;
        let root = MaterializationRoot::open_or_create(directory.path())?;
        let intent = intent();
        let workspace = open_or_create_workspace(&root, &intent, &local_generation(&intent)?)?;
        let handshake = workspace
            .path()
            .parent()
            .ok_or("profile parent directory")?
            .join(".native-parent-ready");

        let mut owner = Command::new(std::env::current_exe()?)
            .arg("native_launch_parent_crash_fixture")
            .env(
                "PROFILE_BRIDGE_TEST_NATIVE_PARENT_CRASH_ROOT",
                workspace.path(),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let started = Instant::now();
        while !handshake.exists() && started.elapsed() < Duration::from_secs(6) {
            std::thread::sleep(Duration::from_millis(25));
        }
        if !handshake.exists() {
            let _ = owner.kill();
            let _ = owner.wait();
            return Err("native test child failed to inherit its OS guard".into());
        }
        // Actual TerminateProcess via std::process::Child::kill, not an
        // in-process simulated drop or mocked file-lock predicate.
        owner.kill()?;
        owner.wait()?;
        assert!(
            crate::browser_execution::browser_writer_locks_absent_at(workspace.path())?,
            "Firefox writer is not yet present; the inherited guard is decisive"
        );
        assert!(
            ClosedSyncAdmission::try_acquire(&workspace)?.is_none(),
            "Rust parent is dead but native child must still exclude new Open/Sync"
        );
        let device = DeviceId::parse("device_native_os_kill")?;
        assert!(matches!(
            BridgeWorkspaceLock::acquire_or_recover_interrupted(&workspace, &device, 1),
            Err(crate::local_profile::LocalProfileError::LockBusy)
        ));
        assert!(
            DeliveryActivationGuard::acquire(&root).is_err(),
            "installer or local Delete cannot bypass a live orphan launch"
        );

        // The kernel share-deny handle vanishes when the child exits; neither
        // PID polling nor a new persistent state machine is used to recover.
        let deadline = Instant::now() + Duration::from_secs(12);
        let _recovered = loop {
            if let Some(admission) = ClosedSyncAdmission::try_acquire(&workspace)? {
                break admission;
            }
            if Instant::now() >= deadline {
                return Err("OS gate did not release when the native child exited".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        fs::remove_file(handshake)?;
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn lost_sdk_ready_after_native_writer_observation_is_bounded()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};

        let directory = tempfile::tempdir()?;
        let writer = hold_native_writer_lock(directory.path())?;
        let mut child = spawn_native_adapter_fixture(1500)?;
        let ready = AtomicBool::new(false);
        let started = Instant::now();
        let outcome = super::await_adapter_or_native_release(
            &mut child,
            directory.path(),
            &ready,
            Duration::from_millis(50),
            &std::sync::atomic::AtomicBool::new(false),
        );
        assert_eq!(outcome, Err(LocalOpenError::LaunchConfirmation));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "the missing SDK Ready must not wait for an active native writer forever"
        );
        assert!(
            child.try_wait()?.is_none(),
            "missing Ready cannot authorize killing an active browser"
        );
        // The synthetic child does not inherit the shipping Windows
        // share-deny gate; terminate only this deliberately isolated fixture.
        child.kill()?;
        child.wait()?;
        drop(writer);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn startup_diagnostic_deadline_never_detaches_an_unconfirmed_adapter()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};

        let root = tempfile::tempdir()?;
        for ready_seen in [false, true] {
            let mut child = spawn_native_adapter_fixture(600)?;
            let ready = AtomicBool::new(ready_seen);
            let started = Instant::now();
            let outcome = super::await_adapter_or_native_release(
                &mut child,
                root.path(),
                &ready,
                Duration::from_millis(50),
                &std::sync::atomic::AtomicBool::new(false),
            );
            assert_eq!(outcome, Err(LocalOpenError::LaunchConfirmation));
            assert!(
                started.elapsed() < Duration::from_millis(450),
                "the foreground owner must return after bounded launch uncertainty"
            );
            assert!(
                child.try_wait()?.is_none(),
                "unconfirmed startup must not force-terminate the adapter"
            );
            // This isolated fixture has no inherited shipping gate; explicitly
            // clean up only its own test process after the assertion.
            child.kill()?;
            child.wait()?;
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn late_firefox_writer_cannot_start_after_native_profile_admission_is_released()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::local_profile::{ClosedSyncAdmission, MaterializationRoot};
        use std::process::{Command, Stdio};
        use std::sync::atomic::AtomicBool;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let directory = tempfile::tempdir()?;
        let root = MaterializationRoot::open_or_create(directory.path())?;
        let intent = intent();
        let workspace = open_or_create_workspace(&root, &intent, &local_generation(&intent)?)?;
        let owner_workspace = workspace.clone();
        let (admitted_tx, admitted_rx) = mpsc::channel();
        let owner = std::thread::spawn(move || {
            // This is the same kernel admission held across ordinary Open and
            // its post-Close callback in the shipping path.
            let _admission = ClosedSyncAdmission::try_acquire(&owner_workspace)
                .expect("kernel admission")
                .expect("exclusive native profile owner");
            admitted_tx.send(()).expect("admitted signal");
            let native_child_guard =
                crate::local_profile::native_child_launch_guard_stdout(owner_workspace.path())
                    .expect("inherited Windows launch admission");
            let mut child = Command::new(std::env::current_exe().expect("test executable"))
                .arg("native_adapter_child_fixture")
                .env(
                    "PROFILE_BRIDGE_TEST_CHILD_LATE_WRITER_ROOT",
                    owner_workspace.path(),
                )
                .stdin(Stdio::null())
                .stdout(native_child_guard)
                .stderr(Stdio::null())
                .spawn()
                .expect("real Windows child");
            let ready = AtomicBool::new(false);
            let outcome = super::await_adapter_or_native_release(
                &mut child,
                owner_workspace.path(),
                &ready,
                Duration::from_millis(50),
                &std::sync::atomic::AtomicBool::new(false),
            );
            // Rust deliberately releases the profile admission on timeout.
            // The child, not this parent thread, retains kernel ownership.
            (outcome, child)
        });
        admitted_rx.recv_timeout(Duration::from_secs(5))?;
        let (outcome, mut child) = owner.join().expect("native owner thread");
        assert_eq!(outcome, Err(LocalOpenError::LaunchConfirmation));
        assert!(
            ClosedSyncAdmission::try_acquire(&workspace)?.is_none(),
            "child-inherited OS guard must exclude Open/Sync after Rust returns"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut late_writer_observed = false;
        while Instant::now() < deadline {
            if !crate::browser_execution::browser_writer_locks_absent_at(workspace.path())? {
                late_writer_observed = true;
                assert!(
                    ClosedSyncAdmission::try_acquire(&workspace)?.is_none(),
                    "a late Firefox writer must never race a second Open or Sync"
                );
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            late_writer_observed,
            "child did not acquire the real native lock"
        );
        assert!(
            child.wait()?.success(),
            "late Firefox writer must exit naturally without Bridge termination"
        );
        assert!(crate::browser_execution::browser_writer_locks_absent_at(
            workspace.path()
        )?);
        let _next = ClosedSyncAdmission::try_acquire(&workspace)?
            .ok_or("owner did not release after child exit")?;
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires PROFILE_BRIDGE_TEST_PYTHON"]
    fn successful_python_exit_without_sdk_ready_never_confirms_close()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;
        use std::path::PathBuf;

        let python = std::env::var_os("PROFILE_BRIDGE_TEST_PYTHON")
            .map(PathBuf::from)
            .ok_or("PROFILE_BRIDGE_TEST_PYTHON is required")?;
        let directory = tempfile::tempdir()?;
        let runtime_root = directory.path().join("runtime");
        fs::create_dir_all(runtime_root.join("camouhost"))?;
        fs::write(runtime_root.join(ENTRYPOINT), b"import sys\nsys.exit(0)\n")?;
        let folder = directory.path().join("profile");
        fs::create_dir(&folder)?;
        fs::create_dir(folder.join("user_data"))?;
        assert_eq!(
            run_python_with_executable(&python, &runtime_root, &folder, "--local-open", None)?,
            super::NativeBrowserCompletion::LaunchFailed,
            "process exit before BrowserReady is a launch failure, not a Close failure"
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires PROFILE_BRIDGE_TEST_PYTHON"]
    fn native_writer_exiting_before_sdk_ready_has_distinct_unsynced_outcome()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;
        use std::path::PathBuf;

        let python = std::env::var_os("PROFILE_BRIDGE_TEST_PYTHON")
            .map(PathBuf::from)
            .ok_or("PROFILE_BRIDGE_TEST_PYTHON is required")?;
        let directory = tempfile::tempdir()?;
        let runtime_root = directory.path().join("runtime");
        fs::create_dir_all(runtime_root.join("camouhost"))?;
        fs::write(
            runtime_root.join(ENTRYPOINT),
            br#"import sys
import time
from pathlib import Path
root = Path(sys.argv[2])
lock = root / 'user_data' / 'parent.lock'
lock.parent.mkdir(parents=True, exist_ok=True)
with lock.open('ab', buffering=0):
    time.sleep(1.0)
# Native owner was observed, then released, without SDK Ready or a final
# Firefox SessionStore checkpoint. Never fabricate an automatic Save.
sys.exit(0)
"#,
        )?;
        let folder = directory.path().join("profile");
        fs::create_dir(&folder)?;
        assert_eq!(
            run_python_with_executable(&python, &runtime_root, &folder, "--local-open", None)?,
            super::NativeBrowserCompletion::PreReadyWriterExited,
        );
        assert!(crate::browser_execution::browser_writer_locks_absent_at(
            &folder
        )?);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires PROFILE_BRIDGE_TEST_PYTHON"]
    fn windows_python_missing_playwright_close_event_does_not_certify_clean()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;
        use std::path::PathBuf;
        use std::time::{Duration, Instant};

        let python = std::env::var_os("PROFILE_BRIDGE_TEST_PYTHON")
            .map(PathBuf::from)
            .ok_or("PROFILE_BRIDGE_TEST_PYTHON is required")?;
        let directory = tempfile::tempdir()?;
        let runtime_root = directory.path().join("runtime");
        fs::create_dir_all(runtime_root.join("camouhost"))?;
        fs::write(
            runtime_root.join(ENTRYPOINT),
            format!(
                r#"import sys
import time
from pathlib import Path
root = Path(sys.argv[2])
lock = root / 'user_data' / 'parent.lock'
lock.parent.mkdir(parents=True, exist_ok=True)
with lock.open('ab', buffering=0):
    sys.stderr.write({:?} + '\n')
    sys.stderr.flush()
    time.sleep(1.0)
# Deliberately emit no Playwright BrowserContext.close event.
# The driver process remains stuck after the native writer is gone.
time.sleep(15)
(root / 'adapter_was_not_stopped').write_text('unsafe')
"#,
                CAMOUHOST_LAUNCH_READY_EVENT
            ),
        )?;
        fs::write(runtime_root.join(LOCK), b"test-runtime-lock")?;
        let folder = directory.path().join("profile");
        fs::create_dir(&folder)?;
        let started = Instant::now();
        assert_eq!(
            run_python_with_executable(&python, &runtime_root, &folder, "--local-open", None,)?,
            super::NativeBrowserCompletion::CloseUnconfirmed,
            "native writer release must not forge a clean Firefox checkpoint"
        );
        assert!(started.elapsed() >= Duration::from_secs(2));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!folder.join("adapter_was_not_stopped").exists());
        assert!(crate::browser_execution::browser_writer_locks_absent_at(
            &folder
        )?);
        Ok(())
    }

    #[test]
    fn post_close_playwright_driver_failure_does_not_invalidate_native_close_proof() {
        assert!(super::adapter_completed_after_native_close(
            "--local-open",
            true,
            false
        ));
        // Driver teardown failed after the official BrowserContext.close event;
        // Rust still gates cloud Sync on the native Windows Firefox file lock.
        assert!(super::adapter_completed_after_native_close(
            "--local-open",
            false,
            true
        ));
        // Launch/runtime failures without the exact native close event remain errors.
        assert!(!super::adapter_completed_after_native_close(
            "--local-open",
            false,
            false
        ));
        assert!(!super::adapter_completed_after_native_close(
            "--other", false, true
        ));
    }

    #[test]
    fn only_the_exact_playwright_ready_event_confirms_health_once() {
        use std::cell::Cell;

        let calls = Cell::new(0);
        let mut confirmation = Some(|| {
            calls.set(calls.get() + 1);
            true
        });

        assert_eq!(
            observe_runtime_ready_line(
                "camouhost_stage phase=launch step=ready-extra",
                &mut confirmation
            ),
            None
        );
        assert_eq!(calls.get(), 0);
        assert_eq!(
            observe_runtime_ready_line(CAMOUHOST_LAUNCH_READY_EVENT, &mut confirmation),
            Some(true)
        );
        assert_eq!(
            observe_runtime_ready_line(CAMOUHOST_LAUNCH_READY_EVENT, &mut confirmation),
            None
        );
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn failed_health_confirmation_is_reported_and_not_retried() {
        use std::cell::Cell;

        let calls = Cell::new(0);
        let mut confirmation = Some(|| {
            calls.set(calls.get() + 1);
            false
        });
        assert_eq!(
            observe_runtime_ready_line(CAMOUHOST_LAUNCH_READY_EVENT, &mut confirmation),
            Some(false)
        );
        assert_eq!(
            observe_runtime_ready_line(CAMOUHOST_LAUNCH_READY_EVENT, &mut confirmation),
            None
        );
        assert_eq!(calls.get(), 1);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires PROFILE_BRIDGE_TEST_PYTHON"]
    fn windows_python_stderr_ready_event_confirms_pending_delivery_health()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;
        use std::path::PathBuf;

        let python = std::env::var_os("PROFILE_BRIDGE_TEST_PYTHON")
            .map(PathBuf::from)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "PROFILE_BRIDGE_TEST_PYTHON was not set by the Windows test job",
                )
            })?;
        let directory = tempfile::tempdir()?;
        let runtime_root = directory.path().join("runtime");
        fs::create_dir_all(runtime_root.join("camouhost"))?;
        fs::write(
            runtime_root.join(ENTRYPOINT),
            format!(
                r#"import sys
sys.stderr.write({:?} + '\n')
sys.stderr.flush()
"#,
                CAMOUHOST_LAUNCH_READY_EVENT
            ),
        )?;
        fs::write(runtime_root.join(LOCK), b"test-runtime-lock")?;
        let folder = directory.path().join("profile");
        fs::create_dir(&folder)?;
        let state_root = directory.path().join("delivery-state");
        let pending = crate::windows_delivery_runtime::tests::pending_health_confirmation_for_test(
            &state_root,
        )?;

        let before_launch: BeforeLaunch = Box::new(move || {
            let started = pending.start_before_runtime_health().map_err(|_| ())?;
            let ready: ReadyConfirmation =
                Box::new(move || started.confirm_after_runtime_ready().is_ok());
            Ok(Some(ready))
        });
        assert!(
            !run_python_with_executable(
                &python,
                &runtime_root,
                &folder,
                "--local-open",
                Some(before_launch),
            )?
            .confirms_closed_profile(),
            "delivery BrowserReady is not a clean Firefox session receipt"
        );
        assert!(
            crate::windows_delivery_runtime::tests::active_health_confirmed_for_test(&state_root,)?
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires PROFILE_BRIDGE_TEST_PYTHON"]
    fn windows_process_without_ready_event_cannot_confirm_delivery_health()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;
        use std::path::PathBuf;

        let python = std::env::var_os("PROFILE_BRIDGE_TEST_PYTHON")
            .map(PathBuf::from)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "PROFILE_BRIDGE_TEST_PYTHON was not set by the Windows test job",
                )
            })?;
        let directory = tempfile::tempdir()?;
        let runtime_root = directory.path().join("runtime");
        fs::create_dir_all(runtime_root.join("camouhost"))?;
        fs::write(
            runtime_root.join(ENTRYPOINT),
            r#"import sys
sys.stderr.write('camouhost_stage phase=launch step=sdk_enter\n')
sys.stderr.flush()
"#,
        )?;
        fs::write(runtime_root.join(LOCK), b"test-runtime-lock")?;
        let folder = directory.path().join("profile");
        fs::create_dir(&folder)?;
        let state_root = directory.path().join("delivery-state");
        let pending = crate::windows_delivery_runtime::tests::pending_health_confirmation_for_test(
            &state_root,
        )?;

        let before_launch: BeforeLaunch = Box::new(move || {
            let started = pending.start_before_runtime_health().map_err(|_| ())?;
            let ready: ReadyConfirmation =
                Box::new(move || started.confirm_after_runtime_ready().is_ok());
            Ok(Some(ready))
        });
        assert_eq!(
            run_python_with_executable(
                &python,
                &runtime_root,
                &folder,
                "--local-open",
                Some(before_launch),
            ),
            Err(LocalOpenError::LaunchConfirmation)
        );
        assert!(
            !crate::windows_delivery_runtime::tests::active_health_confirmed_for_test(&state_root,)?
        );
        Ok(())
    }

    #[test]
    fn pending_local_data_is_not_a_cloud_save_receipt() {
        let folder = tempfile::tempdir().unwrap();
        mark_local_unsynced(folder.path()).unwrap();
        assert_eq!(
            std::fs::read(folder.path().join(".local-unsynced")).unwrap(),
            b"local-unsynced-v2"
        );
        mark_local_unsynced(folder.path()).unwrap();
        std::fs::write(folder.path().join(".local-unsynced"), b"corrupt").unwrap();
        assert_eq!(
            mark_local_unsynced(folder.path()),
            Err(LocalOpenError::InvalidLocalWorkspace)
        );
    }

    #[test]
    fn ready_without_local_copy_fails_closed_instead_of_creating_a_blank_folder() {
        let directory = tempfile::tempdir().unwrap();
        let root =
            crate::local_profile::MaterializationRoot::open_or_create(directory.path()).unwrap();
        let mut intent = intent();
        intent.status = InitialProfileStatus::Ready;
        let generation = local_generation(&intent).unwrap();
        assert!(matches!(
            open_or_create_workspace(&root, &intent, &generation),
            Err(LocalOpenError::RestoreRequired)
        ));
        assert!(
            root.open_profile_current(&intent.tenant_id, &intent.profile_id)
                .is_err()
        );
    }

    #[test]
    fn local_open_does_not_wait_for_active_cloud_sync_admission()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::local_profile::ClosedSyncAdmission;
        use profile_platform_primitives::DeviceId;

        let directory = tempfile::tempdir()?;
        let root = crate::local_profile::MaterializationRoot::open_or_create(directory.path())?;
        let intent = intent();
        let generation = local_generation(&intent)?;
        let current = open_or_create_workspace(&root, &intent, &generation)?;
        let _sync = ClosedSyncAdmission::try_acquire(&current)?
            .ok_or("native Sync admission not acquired for test")?;
        let device = DeviceId::parse("device_local_sync_open")?;
        assert_eq!(
            super::open_with_before_launch(&root, &intent, &device, directory.path(), None),
            Err(LocalOpenError::RuntimeUnavailable),
            "an offline Open must reach the native runtime even while cloud Sync is blocked"
        );
        assert!(
            current.path().join(".local-unsynced").exists(),
            "no cloud Sync outcome can erase the locally durable dirty marker"
        );
        assert!(!current.path().join("camoufox-config.json").exists());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn post_close_callback_uses_independent_sync_owner() -> Result<(), Box<dyn std::error::Error>> {
        use crate::local_profile::{ClosedSyncAdmission, MaterializationRoot};
        use profile_platform_primitives::DeviceId;

        let directory = tempfile::tempdir()?;
        let root = MaterializationRoot::open_or_create(directory.path())?;
        let intent = intent();
        let device = DeviceId::parse("device_local_sync_open")?;
        let mut callback_ran = false;

        // The fixture has no packaged Python. After the native Open attempt,
        // the callback can claim the cloud-only Sync gate and must never
        // retain the browser's admission across remote network operations.
        let result = super::open_with_before_launch_and_after_close(
            &root,
            &intent,
            &device,
            directory.path(),
            None,
            None,
            None,
            |open_result| {
                assert_eq!(open_result, Err(LocalOpenError::RuntimeUnavailable));
                let workspace = root
                    .open_profile_current(&intent.tenant_id, &intent.profile_id)
                    .expect("existing local profile");
                let sync_only = ClosedSyncAdmission::try_acquire(&workspace)
                    .expect("cloud Sync kernel admission")
                    .expect("cloud owner is independent of local Open");
                assert!(
                    ClosedSyncAdmission::try_acquire(&workspace)
                        .expect("same profile Sync still exclusive")
                        .is_none(),
                    "two cloud Sync owners must never run concurrently"
                );
                assert_eq!(
                    super::open_with_before_launch(&root, &intent, &device, directory.path(), None),
                    Err(LocalOpenError::RuntimeUnavailable),
                    "another Open must not wait for a concurrent network Sync"
                );
                drop(sync_only);
                callback_ran = true;
            },
        );
        assert_eq!(result, Err(LocalOpenError::RuntimeUnavailable));
        assert!(callback_ran);
        let workspace = root.open_profile_current(&intent.tenant_id, &intent.profile_id)?;
        let _after = ClosedSyncAdmission::try_acquire(&workspace)?
            .ok_or("cloud Sync admission was not released after callback")?;
        assert!(workspace.path().join(".local-unsynced").exists());
        Ok(())
    }

    /// An actual independent Windows process holds the cloud Sync OS lock,
    /// simulating an indefinitely slow HTTP/R2 call. Native Open must still
    /// reach its browser runtime without awaiting or clearing that owner.
    #[cfg(windows)]
    #[test]
    fn offline_open_reaches_native_runtime_while_another_process_holds_cloud_sync()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::local_profile::{ClosedSyncAdmission, MaterializationRoot};
        use profile_platform_primitives::DeviceId;
        use std::fs;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let directory = tempfile::tempdir()?;
        let root = MaterializationRoot::open_or_create(directory.path())?;
        let intent = intent();
        let generation = local_generation(&intent)?;
        let workspace = open_or_create_workspace(&root, &intent, &generation)?;
        fs::create_dir_all(workspace.path().join("user_data"))?;
        let original = workspace.path().join("user_data/cookies.sqlite");
        fs::write(&original, b"original-cookies-must-survive-cloud-timeout")?;
        let device = DeviceId::parse("device_offline_open")?;

        let mut child = Command::new(std::env::current_exe()?)
            .arg("native_closed_sync_admission_child")
            .arg("--nocapture")
            .env("PROFILE_BRIDGE_TEST_SYNC_ROOT", root.path())
            .env("PROFILE_BRIDGE_TEST_SYNC_USE_CURRENT", "1")
            .env("PROFILE_BRIDGE_TEST_SYNC_TENANT", intent.tenant_id.as_str())
            .env(
                "PROFILE_BRIDGE_TEST_SYNC_PROFILE",
                intent.profile_id.as_str(),
            )
            .env(
                "PROFILE_BRIDGE_TEST_SYNC_GENERATION",
                workspace.generation_id().as_str(),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        let mut claimed = false;
        for _ in 0..120 {
            match ClosedSyncAdmission::try_acquire(&workspace)? {
                None => {
                    claimed = true;
                    break;
                }
                Some(owner) => drop(owner),
            }
            if child.try_wait()?.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if !claimed {
            let _ = child.kill();
            let _ = child.wait();
            return Err("independent Windows child never claimed cloud Sync".into());
        }

        let start = Instant::now();
        let opened = super::open_with_before_launch(
            &root,
            &intent,
            &device,
            directory.path(), // deliberately no packaged browser runtime
            None,
        );
        let elapsed = start.elapsed();
        let still_in_cloud = child.try_wait()?.is_none();
        // Scope and stop only this disposable child on all result paths.
        let _ = child.kill();
        let _ = child.wait();

        assert_eq!(
            opened,
            Err(LocalOpenError::RuntimeUnavailable),
            "slow cloud Sync cannot block the native Open admission"
        );
        assert!(
            still_in_cloud,
            "the simulated cloud outage ended prematurely"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "native Open was delayed by cloud Sync for {elapsed:?}"
        );
        assert_eq!(
            fs::read(original)?,
            b"original-cookies-must-survive-cloud-timeout"
        );
        assert_eq!(
            fs::read(workspace.path().join(".local-unsynced"))?,
            b"local-unsynced-v2",
            "unconfirmed cloud work must not clear local changes"
        );
        Ok(())
    }

    /// Disposable official Camoufox GUI while a cloud Sync OS lock is active.
    /// CI runs the complete native-test filter without a physical GUI and
    /// deliberately has no scratch SDK / fingerprint / WM_CLOSE controller.
    /// Skip ONLY that absent-fixture case. A partial test configuration is
    /// a setup error, never a false green physical acceptance.
    #[cfg(windows)]
    fn physical_gui_fixture() -> Result<
        Option<(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)>,
        Box<dyn std::error::Error>,
    > {
        let runtime = std::env::var_os("PROFILE_BRIDGE_TEST_NATIVE_RUNTIME_ROOT");
        let fingerprint = std::env::var_os("PROFILE_BRIDGE_TEST_SAVED_FPGEN_CONFIG");
        let scratch = std::env::var_os("PROFILE_BRIDGE_TEST_SCRATCH_ROOT");
        match (runtime, fingerprint, scratch) {
            (None, None, None) => {
                eprintln!("PHYSICAL_GUI_SKIPPED: no isolated Windows GUI fixture");
                Ok(None)
            }
            (Some(runtime), Some(fingerprint), Some(scratch)) => {
                Ok(Some((runtime.into(), fingerprint.into(), scratch.into())))
            }
            _ => {
                Err("incomplete physical GUI test fixture; require all three scratch paths".into())
            }
        }
    }

    /// Force-kill only this disposable Firefox GUI; then reopen the SAME
    /// profile while the cloud Sync admission remains held continuously.
    #[cfg(windows)]
    #[test]
    #[ignore = "requires scoped Firefox kill, then physical WM_CLOSE of recovered GUI"]
    fn real_gui_crash_reopens_same_dirty_profile_during_cloud_outage()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::local_profile::{ClosedSyncAdmission, MaterializationRoot};
        use profile_platform_primitives::DeviceId;
        use std::fs;

        let Some((runtime, fpgen, root_path)) = physical_gui_fixture()? else {
            return Ok(());
        };
        let root = MaterializationRoot::open_or_create(&root_path)?;
        let intent = intent();
        let generation = local_generation(&intent)?;
        let workspace = open_or_create_workspace(&root, &intent, &generation)?;
        fs::create_dir_all(workspace.path().join("user_data"))?;
        let config = workspace.path().join("camoufox-config.json");
        fs::copy(fpgen, &config)?;
        let saved = fs::read(&config)?;
        let proof = workspace.path().join("user_data/r2-preserve-this-file.txt");
        fs::write(&proof, b"same-local-profile-survives-firefox-crash")?;

        let _cloud_sync = ClosedSyncAdmission::try_acquire(&workspace)?
            .ok_or("test cloud Sync lock unavailable")?;
        let device = DeviceId::parse("device_real_gui_crash_r2")?;
        let crashed = super::open_with_before_launch(&root, &intent, &device, &runtime, None);
        assert_eq!(
            crashed,
            Err(LocalOpenError::BrowserNotClosedCleanly),
            "force-killed Firefox must NEVER be classified as Clean"
        );
        assert_eq!(fs::read(&config)?, saved);
        assert_eq!(
            fs::read(&proof)?,
            b"same-local-profile-survives-firefox-crash"
        );
        assert_eq!(
            fs::read(workspace.path().join(".local-unsynced"))?,
            b"local-unsynced-v2"
        );
        eprintln!("R2_NATIVE_CRASH_RECOVERY_REOPEN_STARTED");
        let recovered = super::open_with_before_launch(&root, &intent, &device, &runtime, None);
        assert_eq!(
            recovered,
            Ok(()),
            "same dirty profile must reopen and Close cleanly"
        );
        assert_eq!(fs::read(&config)?, saved);
        assert_eq!(
            fs::read(&proof)?,
            b"same-local-profile-survives-firefox-crash"
        );
        assert_eq!(
            fs::read(workspace.path().join(".local-unsynced"))?,
            b"local-unsynced-v2",
            "no cloud receipt was ever granted"
        );
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "requires test SDK runtime, saved fingerprint, and GUI WM_CLOSE"]
    fn real_gui_open_and_close_work_while_cloud_sync_is_held()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::local_profile::{ClosedSyncAdmission, MaterializationRoot};
        use profile_platform_primitives::DeviceId;
        use std::fs;

        let Some((runtime, fpgen, root_path)) = physical_gui_fixture()? else {
            return Ok(());
        };
        let root = MaterializationRoot::open_or_create(&root_path)?;
        let intent = intent();
        let generation = local_generation(&intent)?;
        let workspace = open_or_create_workspace(&root, &intent, &generation)?;
        fs::create_dir_all(workspace.path().join("user_data"))?;
        let config = workspace.path().join("camoufox-config.json");
        fs::copy(fpgen, &config)?;
        let saved_config = fs::read(&config)?;

        let _cloud_sync = ClosedSyncAdmission::try_acquire(&workspace)?
            .ok_or("could not acquire test cloud Sync lock")?;
        let device = DeviceId::parse("device_real_gui_offline_r2")?;
        let result = super::open_with_before_launch(&root, &intent, &device, &runtime, None);
        assert_eq!(result, Ok(()), "real Firefox GUI must close Clean");
        assert_eq!(fs::read(&config)?, saved_config);
        assert_eq!(
            fs::read(workspace.path().join(".local-unsynced"))?,
            b"local-unsynced-v2",
            "cloud outage must never erase local data"
        );
        Ok(())
    }
    #[test]
    fn draft_without_local_copy_creates_one_local_workspace() {
        let directory = tempfile::tempdir().unwrap();
        let root =
            crate::local_profile::MaterializationRoot::open_or_create(directory.path()).unwrap();
        let intent = intent();
        let generation = local_generation(&intent).unwrap();
        let created = open_or_create_workspace(&root, &intent, &generation).unwrap();
        let reopened = root
            .open_profile_current(&intent.tenant_id, &intent.profile_id)
            .unwrap();
        assert_eq!(created.path(), reopened.path());
    }

    #[test]
    fn same_profile_uses_one_local_folder_without_cloud_versions_or_transport() {
        let mut selected = intent();
        let first = local_generation(&selected).unwrap();
        selected.expected_version = 999;
        selected.status = InitialProfileStatus::Ready;
        assert_eq!(local_generation(&selected).unwrap(), first);
        selected.actor_id = ActorId::parse("actor_02JLOCAL").unwrap();
        assert_eq!(local_generation(&selected).unwrap(), first);
        selected.profile_id = ProfileId::parse("profile_02JLOCAL").unwrap();
        assert_ne!(local_generation(&selected).unwrap(), first);
        let _ = LocalOpenError::ProfileBusy.to_string();
    }

    #[test]
    fn locally_committed_current_reopens_with_stale_crm_projection_without_cloud() {
        let directory = tempfile::tempdir().unwrap();
        let root =
            crate::local_profile::MaterializationRoot::open_or_create(directory.path()).unwrap();
        let draft = intent();
        let generation = local_generation(&draft).unwrap();
        let first = open_or_create_workspace(&root, &draft, &generation).unwrap();
        root.update_profile_current_sync_base(&first, &generation, 11)
            .unwrap();
        std::fs::write(first.path().join(".local-unsynced"), b"local-unsynced-v2").unwrap();
        // Local v11 is a dirty working copy while the CRM projection has
        // advanced to v12. Open must use the local marker without cloud I/O.
        let advanced = open_or_create_workspace(&root, &draft, &generation).unwrap();
        assert_eq!(advanced.profile_version(), 11);
        assert_eq!(advanced.base_generation_id(), Some(&generation));
        assert_eq!(advanced.path(), first.path());

        let mut cached_ready = draft.clone();
        cached_ready.status = InitialProfileStatus::Ready;
        cached_ready.expected_version = 12;
        assert_eq!(
            recheck_workspace_after_writer_admission(&root, &advanced, &cached_ready)
                .unwrap()
                .path(),
            first.path()
        );
        // A newer CRM projection does not block an existing local copy.
        // Local Open stays offline and never replaces the local working folder.
        let reopened = open_or_create_workspace(&root, &cached_ready, &generation).unwrap();
        assert_eq!(reopened.profile_version(), 11);
        assert_eq!(reopened.path(), first.path());
        assert_eq!(
            std::fs::read(reopened.path().join(".local-unsynced")).unwrap(),
            b"local-unsynced-v2"
        );
    }

    #[test]
    fn authoritative_open_gate_preserves_local_pending_and_rejects_foreign_current()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let root = crate::local_profile::MaterializationRoot::open_or_create(directory.path())?;
        let intent = intent();
        let generation = local_generation(&intent)?;
        let workspace =
            root.create_profile_current(&intent.tenant_id, &intent.profile_id, &generation, 11)?;
        let workspace = root.update_profile_current_sync_base(&workspace, &generation, 11)?;
        let authority = |generation, version| super::OpenCurrentAuthority::Ready {
            generation,
            version,
            device_authorized: true,
        };
        let candidate =
            profile_platform_primitives::GenerationId::parse("generation_pending_open")?;
        assert!(super::matches_open_current(
            &workspace,
            &authority(generation.clone(), 11)
        ));
        assert!(!super::matches_open_current(
            &workspace,
            &authority(candidate.clone(), 12)
        ));
        let pending = crate::local_profile::PendingSyncDescriptor::new(
            candidate.clone(),
            [1; 32],
            [2; 32],
            20,
            [3; 32],
            10,
        )?;
        let workspace = root.set_profile_current_pending_sync(&workspace, pending)?;
        assert!(super::matches_open_current(
            &workspace,
            &authority(candidate, 12)
        ));
        assert!(!super::matches_open_current(
            &workspace,
            &authority(
                profile_platform_primitives::GenerationId::parse("generation_foreign_open")?,
                12,
            ),
        ));
        assert!(!super::matches_open_current(
            &workspace,
            &super::OpenCurrentAuthority::Draft { version: 11 },
        ));
        Ok(())
    }

    #[test]
    fn recheck_uses_the_latest_local_marker_after_a_completed_sync() {
        let directory = tempfile::tempdir().unwrap();
        let root =
            crate::local_profile::MaterializationRoot::open_or_create(directory.path()).unwrap();
        let draft = intent();
        let generation = local_generation(&draft).unwrap();
        let observed = open_or_create_workspace(&root, &draft, &generation).unwrap();
        // Simulate a completed Sync between preliminary lookup and OS admission.
        root.update_profile_current_sync_base(&observed, &generation, 2)
            .unwrap();
        let current = recheck_workspace_after_writer_admission(&root, &observed, &draft).unwrap();
        assert_eq!(current.path(), observed.path());
        assert_eq!(current.profile_version(), 2);
        assert_eq!(current.base_generation_id(), Some(&generation));
    }

    #[test]
    fn existing_local_workspace_opens_despite_stale_projection_and_keeps_dirty_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let root =
            crate::local_profile::MaterializationRoot::open_or_create(directory.path()).unwrap();
        let draft = intent();
        let generation = local_generation(&draft).unwrap();
        let workspace = open_or_create_workspace(&root, &draft, &generation).unwrap();
        std::fs::write(
            workspace.path().join(".local-unsynced"),
            b"local-unsynced-v2",
        )
        .unwrap();
        let mut advanced = draft.clone();
        advanced.status = InitialProfileStatus::Ready;
        advanced.expected_version = 2;
        // The UI projection may say READY v2 while the local DRAFT is still
        // v1 and has unsynced browser data. Open must reuse, not reject/reset it.
        let opened = open_or_create_workspace(&root, &advanced, &generation).unwrap();
        assert_eq!(opened.path(), workspace.path());
        assert_eq!(opened.profile_version(), draft.expected_version);
        assert_eq!(
            std::fs::read(workspace.path().join(".local-unsynced")).unwrap(),
            b"local-unsynced-v2"
        );
        // Even a newer version projection cannot replace the same local folder.
        advanced.expected_version = 99;
        let opened_again = open_or_create_workspace(&root, &advanced, &generation).unwrap();
        assert_eq!(opened_again.path(), workspace.path());
        assert_eq!(
            std::fs::read(workspace.path().join(".local-unsynced")).unwrap(),
            b"local-unsynced-v2"
        );
    }
    /// Reuse one native profile and exactly one SDK fingerprint through ten
    /// independent real GUI runs while the cloud Sync owner stays occupied.
    /// Requires a scoped external WM_CLOSE of each disposable Camoufox window.
    #[cfg(windows)]
    #[test]
    #[ignore = "requires isolated SDK/fingerprint fixture and ten scoped GUI WM_CLOSE events"]
    fn real_gui_ten_reopens_keep_identity_and_offline_admission()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::local_profile::{ClosedSyncAdmission, MaterializationRoot};
        use profile_platform_primitives::DeviceId;
        use std::fs;

        let Some((runtime, fpgen, root_path)) = physical_gui_fixture()? else {
            return Ok(());
        };
        let root = MaterializationRoot::open_or_create(&root_path)?;
        let intent = intent();
        let generation = local_generation(&intent)?;
        let workspace = open_or_create_workspace(&root, &intent, &generation)?;
        fs::create_dir_all(workspace.path().join("user_data"))?;
        let config = workspace.path().join("camoufox-config.json");
        fs::copy(fpgen, &config)?;
        let saved_config = fs::read(&config)?;
        let evidence = workspace.path().join("user_data/repeated-open-proof.txt");
        fs::write(&evidence, b"one-local-profile-unchanged-through-ten-runs")?;
        let _cloud_sync = ClosedSyncAdmission::try_acquire(&workspace)?
            .ok_or("test cloud Sync owner unavailable")?;
        let device = DeviceId::parse("device_real_gui_ten_reopens")?;

        for cycle in 1..=10 {
            eprintln!("R3_REAL_GUI_OPEN_STARTED cycle={cycle}");
            assert_eq!(
                super::open_with_before_launch(&root, &intent, &device, &runtime, None),
                Ok(()),
                "native GUI cycle {cycle} must finish with proven clean Firefox Close"
            );
            assert_eq!(
                fs::read(&config)?,
                saved_config,
                "fingerprint changed on GUI cycle {cycle}"
            );
            assert_eq!(
                fs::read(&evidence)?,
                b"one-local-profile-unchanged-through-ten-runs",
                "local test bytes changed on GUI cycle {cycle}"
            );
            assert_eq!(
                fs::read(workspace.path().join(".local-unsynced"))?,
                b"local-unsynced-v2",
                "a cloud-owned stall cannot claim a Save receipt on cycle {cycle}"
            );
            assert!(
                crate::browser_execution::browser_writer_locks_absent(&workspace)?,
                "native Firefox lock retained after cycle {cycle}"
            );
            eprintln!("R3_REAL_GUI_CLEAN_DONE cycle={cycle}");
        }
        Ok(())
    }
    /// Three independently invoked Windows processes test the existing
    /// production local Open owner, not a new browser manager:
    /// start -> supervisor kills only this Rust test process after actual SDK
    /// Ready while Firefox remains alive; probe -> still-live Firefox excludes
    /// a new Open; recover -> user WM_CLOSE was delivered to orphaned Firefox,
    /// and the same dirty folder can be reopened and closed normally.
    #[cfg(windows)]
    #[test]
    #[ignore = "requires isolated SDK fixture, scoped Rust test process kill and two WM_CLOSE events"]
    fn real_gui_bridge_process_death_preserves_browser_and_recovers()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::local_profile::MaterializationRoot;
        use profile_platform_primitives::DeviceId;
        use std::fs;
        use std::io::ErrorKind;

        let Some((runtime, fpgen, root_path)) = physical_gui_fixture()? else {
            return Ok(());
        };
        let phase = std::env::var("PROFILE_BRIDGE_TEST_OWNER_CRASH_PHASE")
            .map_err(|_| "PROFILE_BRIDGE_TEST_OWNER_CRASH_PHASE required with GUI fixture")?;
        if !matches!(phase.as_str(), "start" | "probe" | "recover") {
            return Err("invalid scoped owner-crash test phase".into());
        }
        let root = MaterializationRoot::open_or_create(&root_path)?;
        let intent = intent();
        let generation = local_generation(&intent)?;
        let workspace = open_or_create_workspace(&root, &intent, &generation)?;
        let config = workspace.path().join("camoufox-config.json");
        let proof = workspace.path().join("user_data/owner-crash-proof.txt");
        if phase == "start" {
            fs::create_dir_all(workspace.path().join("user_data"))?;
            if config.exists() || proof.exists() {
                return Err("refuse to overwrite existing crash test identity".into());
            }
            fs::copy(&fpgen, &config)?;
            fs::write(&proof, b"original-test-cookies-must-survive")?;
        } else if !config.is_file() || !proof.is_file() {
            return Err("original crash test identity or proof missing".into());
        }
        let initial_identity = fs::read(fpgen)?;
        assert_eq!(fs::read(&config)?, initial_identity);
        assert_eq!(fs::read(&proof)?, b"original-test-cookies-must-survive");
        let device = DeviceId::parse("device_real_bridge_process_crash")?;

        if phase == "start" {
            eprintln!("R4_BRIDGE_OWNER_START_NATIVE_OPEN");
            let outcome = super::open_with_before_launch(&root, &intent, &device, &runtime, None);
            return Err(format!(
                "the scoped external controller did not kill the Rust owner: {outcome:?}"
            )
            .into());
        }

        if phase == "probe" {
            // Firefox still owns the original native parent.lock. The Rust
            // admission from the killed parent cannot fabricate another owner.
            eprintln!("R4_BRIDGE_OWNER_PROBE_WHILE_FIREFOX_LIVE");
            assert_eq!(
                super::open_with_before_launch(&root, &intent, &device, &runtime, None),
                Err(LocalOpenError::ProfileBusy),
                "new Open must be excluded while orphaned Firefox still owns profile files"
            );
        } else {
            eprintln!("R4_BRIDGE_OWNER_RECOVER_OPEN_STARTED");
            assert_eq!(
                super::open_with_before_launch(&root, &intent, &device, &runtime, None),
                Ok(()),
                "same profile must reopen after orphaned Firefox was closed"
            );
            assert!(crate::browser_execution::browser_writer_locks_absent(
                &workspace
            )?);
        }
        assert_eq!(fs::read(&config)?, initial_identity);
        assert_eq!(fs::read(&proof)?, b"original-test-cookies-must-survive");
        assert_eq!(
            fs::read(workspace.path().join(".local-unsynced"))?,
            b"local-unsynced-v2"
        );
        assert!(!matches!(
            fs::metadata(workspace.path().join(".local-unsynced")),
            Err(ref error) if error.kind() == ErrorKind::NotFound
        ));
        eprintln!("R4_BRIDGE_OWNER_PHASE_PASS phase={phase}");
        Ok(())
    }
}
