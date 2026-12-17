//! Bounded, non-authoritative, typed operator observations.
//! Not a lifecycle journal: this file never grants a lease, a save, a retry or a profile action.
//! Every stored value is a closed enum or a locally generated non-secret timestamp/identifier.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const DIRECTORY: &str = "diagnostics";
const MAX_RECORD_BYTES: u64 = 1_024;
const MAX_EVENTS: usize = 48;
const MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
const MAX_REPORT_BYTES: usize = 20_480;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static OPERATION_ID: OnceLock<String> = OnceLock::new();

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Stage {
    InstallPrepare,
    InstallVerified,
    InstallActivate,
    OpenRequested,
    GenerationSelection,
    LocalRecovery,
    CloudMaterialization,
    BrowserPreflight,
    CamouhostLaunch,
    CamouhostStartup,
    CamouhostIdentity,
    CamouhostFpgen,
    CamouhostGpuProbe,
    CamouhostGpuRetry,
    CamouhostGpuFallback,
    CamouhostOptionsReady,
    CamouhostSdkEnter,
    CamouhostBrowserEntered,
    CamouhostNavigation,
    CamouhostCleanup,
    CamouhostDriverReleased,
    BrowserReady,
    BrowserVisible,
    BrowserClosed,
    LocalUnsynced,
    CloudSaveAttempt,
    CloudSaveConfirmed,
    SyncReconnect,
    SyncCurrentReadback,
    SyncSnapshot,
    SyncAdmission,
    SyncWriteAdmission,
    SyncContainerWrite,
    SyncPublish,
    SyncUploadAuthorization,
    SyncObjectPut,
    SyncObjectVerify,
    SyncCommitRequest,
    SyncCommitObserve,
    SyncColdProof,
    SyncOwnershipCheck,
    SyncRetirementAdmission,
    GenerationFetchVerify,
    GenerationHttpHeaders,
    GenerationHttpBodyWait,
    GenerationSinkWrite,
    GenerationSpoolFlush,
    GenerationSpoolReadback,
    GenerationSha256Open,
    GenerationMetadataVerify,
    GenerationSha256StreamCopy,
    GenerationObjectRecheck,
    GenerationNativeMaterialize,
    SyncColdCompare,
    CleanupDiscovery,
    CleanupLocal,
    LocalDelete,
    RecoveryRequired,
    Pairing,
    Delivery,
    RuntimeIdentityObserved,
    Transport,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Outcome {
    Started,
    Observed,
    Succeeded,
    Failed,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Cloud {
    Unknown,
    NotConfirmed,
    CommittedExact,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Cause {
    None,
    InstallBlocked,
    DownloadFailed,
    IntegrityFailed,
    LocalStateUncertain,
    LocalDeleteCloudUnconfirmed,
    BrowserUnavailable,
    BrowserConfigMismatch,
    BrowserProfileBusy,
    BrowserOperationInProgress,
    BrowserLocalCacheUnavailable,
    BrowserRecoveryRequired,
    BrowserRouteUnstable,
    BrowserRuntimeLaunchFailed,
    BrowserIdentityPreparationFailed,
    CoordinatorLeaseConflict,
    CoordinatorUncertain,
    CloudRestoreUnavailable,
    CloudSaveFailed,
    CloudSaveRejected,
    OtherSafeFailure,
    RuntimeDependency,
    RuntimeContract,
    RuntimeTimeout,
    RuntimeIo,
    RuntimeClosed,
    RuntimeUnexpected,
    DownloadDns,
    DownloadConnect,
    DownloadTls,
    DownloadHttp,
    DownloadTimeout,
    DownloadStalled,
    DownloadSize,
    DownloadDisk,
    DownloadRedirect,
    DownloadProcess,
    NetworkDns,
    NetworkConnect,
    NetworkTls,
    NetworkTimeout,
    NetworkRedirect,
    NetworkResponseSize,
    NetworkLocalIo,
    NetworkHttp,
    NetworkConnectionReset,
    NetworkConnectionAborted,
    NetworkBrokenPipe,
    NetworkUnexpectedEof,
    NetworkUnclassified,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum TransportOperation {
    Machine,
    Pairing,
    GenerationGet,
    GenerationPut,
    Delivery,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TransportObservation {
    operation: TransportOperation,
    status: Option<u16>,
    correlation_id: Option<String>,
    bytes: Option<u64>,
}

fn valid_transport_correlation(value: &str) -> bool {
    value.starts_with("corr_")
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl TransportObservation {
    fn valid(&self) -> bool {
        self.status
            .is_none_or(|status| (100..=599).contains(&status))
            && self
                .correlation_id
                .as_deref()
                .is_none_or(valid_transport_correlation)
            && self
                .bytes
                .is_none_or(|bytes| bytes <= 8 * 1024 * 1024 * 1024)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    schema_version: u8,
    time_unix_ms: u64,
    operation_id: String,
    stage: Stage,
    outcome: Outcome,
    cloud: Cloud,
    cause: Cause,
    duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    open_pages: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verified_runtime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verified_sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transport: Option<TransportObservation>,
}

fn unix_ms() -> Option<u64> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis(),
    )
    .ok()
}

fn operation_id() -> &'static str {
    OPERATION_ID.get_or_init(|| {
        format!(
            "op_{:08x}_{:016x}",
            std::process::id(),
            unix_ms().unwrap_or(0)
        )
    })
}

/// A best-effort, local-only observation. Failure is never an application failure.
pub fn record_current(
    stage: Stage,
    outcome: Outcome,
    cloud: Cloud,
    cause: Cause,
    duration_ms: u64,
) {
    if let Some(root) = installed_root() {
        record_at(&root, stage, outcome, cloud, cause, duration_ms);
    }
}

/// One completed native Save or generation subphase. The closed stage enum and
/// bounded elapsed value are readable in the installed diagnostic journal or
/// existing disposable Windows QA runner's stderr. Only successful boundaries
/// call this; a diagnostic never grants Save, retry, Restore or R2 retirement.
pub(crate) fn record_generation_phase(stage: Stage, started: Instant) {
    record_generation_duration(stage, started.elapsed());
}

pub(crate) fn record_generation_duration(stage: Stage, elapsed: std::time::Duration) {
    let elapsed_ms = u64::try_from(elapsed.as_millis())
        .unwrap_or(u64::MAX)
        .min(86_400_000);
    record_current(
        stage,
        Outcome::Succeeded,
        Cloud::Unknown,
        Cause::None,
        elapsed_ms,
    );
    eprintln!("bridge_generation_subphase stage={stage:?} elapsed_ms={elapsed_ms}");
}

/// The installer already owns its trusted installation root; no URI may select this path.
pub fn record_at(
    root: &Path,
    stage: Stage,
    outcome: Outcome,
    cloud: Cloud,
    cause: Cause,
    duration_ms: u64,
) {
    let _ = try_record(
        root,
        stage,
        outcome,
        cloud,
        cause,
        duration_ms,
        ObservationExtra::None,
    );
}

fn installed_root() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let coordinator =
        crate::windows_delivery_handoff::DeliveryHandoffCoordinator::from_current_executable(
            executable,
        )
        .ok()?;
    coordinator.installed_root().ok().map(Path::to_path_buf)
}

fn linked_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x0400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn valid_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !linked_or_reparse(&meta))
}

fn journal_dir(root: &Path, create: bool) -> Option<PathBuf> {
    if !root.is_absolute() || !valid_directory(root) || !valid_directory(&root.join("state")) {
        return None;
    }
    // The Windows delivery state store rejects ANY unknown state/ child.
    // Diagnostics must stay a sibling of state/, never inside that journal.
    let path = root.join(DIRECTORY);
    if create {
        match fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&path).ok()?;
            }
            Err(_) => return None,
        }
    }
    valid_directory(&path).then_some(path)
}

enum ObservationExtra<'a> {
    None,
    Pages(u16),
    VerifiedRuntime {
        sequence: u64,
        release_id: &'a str,
    },
    #[cfg(any(windows, test))]
    Transport(TransportObservation),
}

fn try_record(
    root: &Path,
    stage: Stage,
    outcome: Outcome,
    cloud: Cloud,
    cause: Cause,
    duration_ms: u64,
    extra: ObservationExtra<'_>,
) -> Option<()> {
    let (open_pages, runtime, transport) = match extra {
        ObservationExtra::None => (None, None, None),
        ObservationExtra::Pages(count) => (Some(count), None, None),
        ObservationExtra::VerifiedRuntime {
            sequence,
            release_id,
        } => (None, Some((sequence, release_id)), None),
        #[cfg(any(windows, test))]
        ObservationExtra::Transport(detail) => (None, None, Some(detail)),
    };
    let directory = journal_dir(root, true)?;
    let now = unix_ms()?;
    let record = Observation {
        schema_version: 1,
        time_unix_ms: now,
        operation_id: operation_id().to_owned(),
        stage,
        outcome,
        cloud,
        cause,
        duration_ms,
        open_pages,
        verified_runtime: runtime.map(|(_, id)| id.to_owned()),
        verified_sequence: runtime.map(|(sequence, _)| sequence),
        transport,
    };
    let bytes = serde_json::to_vec(&record).ok()?;
    if bytes.len() > MAX_RECORD_BYTES as usize {
        return None;
    }
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let file_path = directory.join(format!(
        "event-{now:016x}-{:08x}-{sequence:016x}.json",
        std::process::id()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file_path)
        .ok()?;
    file.write_all(&bytes).and_then(|()| file.sync_all()).ok()?;
    prune(&directory, now);
    Some(())
}

fn is_event_name(value: &str) -> bool {
    value.starts_with("event-")
        && value.ends_with(".json")
        && value.len() <= 90
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'.'
        })
}

fn observations(root: &Path) -> Vec<Observation> {
    let Some(directory) = journal_dir(root, false) else {
        return Vec::new();
    };
    let Some(now) = unix_ms() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    // A corrupt, partial, foreign, oversized or link file is ignored, never displayed.
    for item in entries.flatten().take(2_048) {
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if !is_event_name(name) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(item.path()) else {
            continue;
        };
        if !meta.is_file() || linked_or_reparse(&meta) || meta.len() > MAX_RECORD_BYTES {
            continue;
        }
        let Ok(file) = File::open(item.path()) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file
            .take(MAX_RECORD_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() > MAX_RECORD_BYTES as usize
        {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Observation>(&bytes) else {
            continue;
        };
        if record.schema_version != 1
            || record.time_unix_ms > now.saturating_add(60_000)
            || now.saturating_sub(record.time_unix_ms) > MAX_AGE_MS
            || record.operation_id.len() != 28
            || !record.operation_id.starts_with("op_")
            || !record.operation_id[3..]
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'_')
            || record.duration_ms > 86_400_000
            || record.open_pages.is_some_and(|count| count > 512)
            || match &record.transport {
                Some(detail) => {
                    record.stage != Stage::Transport
                        || record.cloud != Cloud::Unknown
                        || record.outcome != Outcome::Failed
                        || !detail.valid()
                }
                None => record.stage == Stage::Transport,
            }
            || match (&record.verified_runtime, record.verified_sequence) {
                (None, None) => false,
                (Some(id), Some(sequence)) => {
                    record.stage != Stage::RuntimeIdentityObserved
                        || record.outcome != Outcome::Observed
                        || sequence == 0
                        || !valid_runtime_release_id(id)
                }
                _ => true,
            }
        {
            continue;
        }
        // The filename is generated by the same owner and encodes the event
        // timestamp. Malformed or mismatched records remain non-authoritative.
        let stamp = name
            .strip_prefix("event-")
            .and_then(|tail| tail.split('-').next())
            .and_then(|hex| u64::from_str_radix(hex, 16).ok());
        if stamp != Some(record.time_unix_ms) {
            continue;
        }
        records.push((name.to_owned(), record));
    }
    records.sort_by(|a, b| {
        a.1.time_unix_ms
            .cmp(&b.1.time_unix_ms)
            .then_with(|| a.0.cmp(&b.0))
    });
    if records.len() > MAX_EVENTS {
        records.drain(..records.len() - MAX_EVENTS);
    }
    records.into_iter().map(|(_, event)| event).collect()
}

fn prune(directory: &Path, now: u64) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut files = Vec::new();
    for item in entries.flatten().take(2_048) {
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if !is_event_name(name) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(item.path()) else {
            continue;
        };
        if !meta.is_file() || linked_or_reparse(&meta) {
            continue;
        }
        files.push((name.to_owned(), item.path()));
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let excess = files.len().saturating_sub(MAX_EVENTS);
    for (index, (name, path)) in files.into_iter().enumerate() {
        let timestamp = name
            .split('-')
            .nth(1)
            .and_then(|hex| u64::from_str_radix(hex, 16).ok());
        if index < excess || timestamp.is_some_and(|stamp| now.saturating_sub(stamp) > MAX_AGE_MS) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Failure-only persistence in the existing bounded diagnostic report, never
/// a synchronization or retry receipt. No URL/body/header/error text.
#[cfg(windows)]
pub(crate) fn record_transport_failure(
    operation: TransportOperation,
    correlation: Option<&str>,
    status: Option<u16>,
    bytes: Option<u64>,
    cause: Cause,
    duration_ms: u64,
) {
    if let Some(root) = installed_root() {
        record_transport_failure_at(
            &root,
            operation,
            correlation,
            status,
            bytes,
            cause,
            duration_ms,
        );
    }
}

#[cfg(any(windows, test))]
fn record_transport_failure_at(
    root: &Path,
    operation: TransportOperation,
    correlation: Option<&str>,
    status: Option<u16>,
    bytes: Option<u64>,
    cause: Cause,
    duration_ms: u64,
) {
    let detail = TransportObservation {
        operation,
        correlation_id: correlation
            .filter(|v| valid_transport_correlation(v))
            .map(str::to_owned),
        status,
        bytes,
    };
    if detail.valid() {
        let _ = try_record(
            root,
            Stage::Transport,
            Outcome::Failed,
            Cloud::Unknown,
            cause,
            duration_ms,
            ObservationExtra::Transport(detail),
        );
    }
}

/// Observed live Playwright pages (tabs), never inferred restored tab count or window count.
/// There are no titles, addresses or raw browser IPC bytes in this event.
/// Installer-only download evidence. Source and error classification are owned
/// by the verified Windows asset fetcher. No URL, destination or proxy details.
pub fn record_download_failure(root: &Path, cause: Cause) {
    record_at(
        root,
        Stage::InstallPrepare,
        Outcome::Failed,
        Cloud::Unknown,
        cause,
        0,
    );
}

pub fn record_open_pages(count: u16) {
    if count > 512 {
        return;
    }
    if let Some(root) = installed_root() {
        let _ = try_record(
            &root,
            Stage::BrowserVisible,
            Outcome::Observed,
            Cloud::Unknown,
            Cause::None,
            0,
            ObservationExtra::Pages(count),
        );
    }
}

fn valid_runtime_release_id(value: &str) -> bool {
    value
        .strip_prefix("runtime-bundle-v3-sha256-")
        .is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        })
}

/// This source is the existing verified Windows delivery owner, never a
/// diagnostic lookup into canonical delivery state. Not a runtime grant.
pub fn record_runtime_identity(sequence: u64, release_id: &str) {
    if sequence == 0 || !valid_runtime_release_id(release_id) {
        return;
    }
    if let Some(root) = installed_root() {
        let _ = try_record(
            &root,
            Stage::RuntimeIdentityObserved,
            Outcome::Observed,
            Cloud::Unknown,
            Cause::None,
            0,
            ObservationExtra::VerifiedRuntime {
                sequence,
                release_id,
            },
        );
    }
}

/// A diagnostic recommendation is text only, never an executable retry grant.
fn next_safe_step(record: &Observation) -> &'static str {
    match (record.stage, record.outcome, record.cloud) {
        (Stage::LocalUnsynced, _, _) => "PRESERVE_LOCAL_WAIT_FOR_OWNED_RECOVERY",
        (Stage::CloudSaveConfirmed, Outcome::Succeeded, Cloud::CommittedExact) => {
            "NORMAL_NEXT_OPEN"
        }
        (Stage::CloudSaveAttempt, _, Cloud::NotConfirmed) => "CLOUD_NOT_CONFIRMED_PRESERVE_LOCAL",
        (Stage::SyncReconnect, Outcome::Started, _) => "WAIT_FOR_CONNECTION",
        (Stage::SyncReconnect, Outcome::Unconfirmed, _) => {
            "PRESERVE_LOCAL_CHECK_NETWORK_THEN_OWNED_SYNC"
        }
        (
            Stage::InstallPrepare | Stage::InstallVerified | Stage::InstallActivate,
            Outcome::Failed,
            _,
        ) => "RETRY_INSTALLER_AFTER_CHECK",
        (Stage::BrowserPreflight | Stage::CamouhostLaunch, Outcome::Failed, _) => {
            "RETRY_THROUGH_OWNED_OPEN"
        }
        (Stage::OpenRequested, Outcome::Failed, _)
            if record.cause == Cause::BrowserOperationInProgress =>
        {
            "WAIT_FOR_EXISTING_PROFILE_OPERATION"
        }
        (Stage::OpenRequested, Outcome::Failed, _) => "RECHECK_OWNED_RECOVERY",
        _ => "NO_RECOMMENDATION",
    }
}

fn local_confirmation(record: &Observation) -> &'static str {
    match (record.stage, record.outcome, record.cloud) {
        (Stage::LocalUnsynced, Outcome::Unconfirmed, Cloud::NotConfirmed) => {
            "LOCAL_UNSYNCED_RETAINED"
        }
        (Stage::CloudSaveConfirmed, Outcome::Succeeded, Cloud::CommittedExact) => {
            "EXACT_SAVED_BY_OWNER"
        }
        _ => "NOT_OBSERVED",
    }
}

/// A clipboard-friendly explanation of the most recent observed invocation.
/// This is deliberately derived from the existing bounded event records, not
/// from a second lifecycle state, cloud readback or retry authorization.
fn latest_operation_summary(records: &[Observation]) -> String {
    let Some(latest) = records.last() else {
        return "LATEST_OPERATION_STATUS=NO_LOCAL_OBSERVATIONS;AUTHORITY=OBSERVATION_ONLY;NEXT_STEP=CHECK_INSTALLATION\n".to_owned();
    };
    let same_operation = || {
        records
            .iter()
            .filter(|record| record.operation_id == latest.operation_id)
    };
    // Last decisive witness wins. A Close, R2 upload or an earlier successful
    // invocation never establishes a cloud Save for this invocation.
    let save_witness = same_operation().rev().find(|record| {
        matches!(
            (record.stage, record.outcome, record.cloud),
            (
                Stage::CloudSaveConfirmed,
                Outcome::Succeeded,
                Cloud::CommittedExact
            ) | (Stage::CloudSaveAttempt, Outcome::Unconfirmed, _)
                | (Stage::LocalUnsynced, _, _)
        )
    });
    let (status, next_step) = match save_witness {
        Some(record)
            if record.stage == Stage::CloudSaveConfirmed
                && record.outcome == Outcome::Succeeded
                && record.cloud == Cloud::CommittedExact =>
        {
            let ownership_unconfirmed = same_operation()
                .rev()
                .find(|event| event.stage == Stage::SyncOwnershipCheck)
                .is_some_and(|event| event.outcome == Outcome::Unconfirmed);
            (
                "EXACT_CLOUD_SAVE_OBSERVED",
                if ownership_unconfirmed {
                    "CHECK_CLOUD_OWNERSHIP"
                } else {
                    "NORMAL_NEXT_OPEN"
                },
            )
        }
        Some(_)
            if same_operation()
                .rev()
                .find(|event| event.stage == Stage::SyncReconnect)
                .is_some_and(|event| event.outcome == Outcome::Started) =>
        {
            ("WAITING_FOR_SAVE_CONNECTION", "WAIT_FOR_CONNECTION")
        }
        Some(_) => (
            "CLOUD_NOT_CONFIRMED_LOCAL_DATA_RETAINED_OR_UNPROVEN",
            "PRESERVE_LOCAL_CHECK_NETWORK_THEN_OWNED_SYNC",
        ),
        None if same_operation().any(|record| {
            record.stage == Stage::OpenRequested
                && record.outcome == Outcome::Failed
                && record.cause == Cause::BrowserOperationInProgress
        }) =>
        {
            (
                "OPEN_BLOCKED_BY_EXISTING_OPERATION",
                "WAIT_FOR_EXISTING_PROFILE_OPERATION",
            )
        }
        None if same_operation().any(|record| {
            record.stage == Stage::OpenRequested && record.outcome == Outcome::Failed
        }) =>
        {
            ("OPEN_FAILED", "CHECK_FAILURE_STAGE_AND_COPY_REPORT")
        }
        None if same_operation().any(|record| {
            record.stage == Stage::BrowserReady && record.outcome == Outcome::Observed
        }) =>
        {
            ("BROWSER_READY_OBSERVED", "CLOSE_NORMALLY_FOR_SYNC")
        }
        None => ("IN_PROGRESS_OR_UNPROVEN", "CHECK_LATEST_EVENT"),
    };
    // A later Open/Save command wrapper must not hide the concrete failed
    // Camouhost/transport phase. All values come from closed enums, never stderr.
    let failure = same_operation()
        .rev()
        .find(|record| {
            record.outcome == Outcome::Failed
                && record.cause != Cause::None
                && !matches!(record.stage, Stage::OpenRequested | Stage::CloudSaveAttempt)
        })
        .or_else(|| {
            same_operation()
                .rev()
                .find(|record| record.outcome == Outcome::Failed && record.cause != Cause::None)
        })
        .or_else(|| {
            same_operation().rev().find(|record| {
                record.outcome == Outcome::Unconfirmed && record.cause != Cause::None
            })
        });
    let (failure_stage, failure_cause) = failure.map_or_else(
        || ("NONE".to_owned(), "NONE".to_owned()),
        |record| (format!("{:?}", record.stage), format!("{:?}", record.cause)),
    );
    format!(
        "LATEST_OPERATION_STATUS={status};AUTHORITY=OBSERVATION_ONLY;NEXT_STEP={next_step}\nLATEST_OBSERVED_STAGE={:?};OUTCOME={:?};CAUSE={:?}\nLATEST_FAILURE_STAGE={failure_stage};CAUSE={failure_cause}\n",
        latest.stage, latest.outcome, latest.cause,
    )
}

/// Read-only, strictly reconstructed from admitted typed observations. No profile data is read.
#[must_use]
pub fn report_current() -> String {
    installed_root().map_or_else(|| report_at(Path::new("")), |root| report_at(&root))
}

#[must_use]
pub fn report_at(root: &Path) -> String {
    let records = observations(root);
    // The last verified delivery observation may predate an update. Never label
    // it as the CURRENT delivery or treat it as an activation certificate.
    let last_runtime = records.iter().rev().find_map(|record| {
        record
            .verified_runtime
            .as_ref()
            .zip(record.verified_sequence)
    });
    let (release_sequence, runtime) = last_runtime
        .map(|(id, sequence)| (sequence.to_string(), id.clone()))
        .unwrap_or_else(|| ("NOT_OBSERVED".to_owned(), "NOT_OBSERVED".to_owned()));
    let mut report = format!(
        "PROFILE_BRIDGE_DIAGNOSTICS_V1\nBRIDGE_VERSION={}\nLAST_OBSERVED_RELEASE_SEQUENCE={}\nLAST_OBSERVED_RUNTIME_IDENTITY={}\nREPORT_AUTHORITY=LOCAL_OBSERVATIONS_ONLY\n",
        env!("CARGO_PKG_VERSION"),
        release_sequence,
        runtime,
    );
    report.push_str(&latest_operation_summary(&records));
    for record in records {
        let line = format!(
            "TIME_MS={};OP={};STAGE={:?};OUTCOME={:?};CLOUD={:?};CAUSE={:?};DURATION_MS={};LOCAL={};NEXT_SAFE_STEP={}\n",
            record.time_unix_ms,
            record.operation_id,
            record.stage,
            record.outcome,
            record.cloud,
            record.cause,
            record.duration_ms,
            local_confirmation(&record),
            next_safe_step(&record)
        );
        if report.len() + line.len() > MAX_REPORT_BYTES {
            break;
        }
        report.push_str(&line);
        if let Some(detail) = record.transport {
            let detail_line = format!(
                "HTTP_OPERATION={:?};CORRELATION={};STATUS={};BYTES_OBSERVED={}\n",
                detail.operation,
                detail.correlation_id.as_deref().unwrap_or("NOT_AVAILABLE"),
                detail
                    .status
                    .map_or_else(|| "NOT_AVAILABLE".to_owned(), |v| v.to_string()),
                detail
                    .bytes
                    .map_or_else(|| "NOT_AVAILABLE".to_owned(), |v| v.to_string())
            );
            if report.len() + detail_line.len() <= MAX_REPORT_BYTES {
                report.push_str(&detail_line);
            }
        }
        if let Some(pages) = record.open_pages {
            let count_line = format!(
                "OBSERVED_OPEN_PAGES={pages};RESTORED_COUNT=UNPROVEN;WINDOW_COUNT=UNKNOWN\n"
            );
            if report.len() + count_line.len() <= MAX_REPORT_BYTES {
                report.push_str(&count_line);
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_ID: AtomicU64 = AtomicU64::new(0);

    fn test_root() -> std::io::Result<PathBuf> {
        let root = std::env::temp_dir().join(format!(
            "bridge-report-{}-{}",
            std::process::id(),
            TEST_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("state"))?;
        Ok(root)
    }

    fn observed(
        operation_id: &str,
        stage: Stage,
        outcome: Outcome,
        cloud: Cloud,
        cause: Cause,
    ) -> Observation {
        Observation {
            schema_version: 1,
            time_unix_ms: 1,
            operation_id: operation_id.to_owned(),
            stage,
            outcome,
            cloud,
            cause,
            duration_ms: 1,
            open_pages: None,
            verified_runtime: None,
            verified_sequence: None,
            transport: None,
        }
    }

    #[test]
    fn generation_proof_phases_remain_closed_typed_diagnostic_observations()
    -> Result<(), Box<dyn std::error::Error>> {
        for (stage, wire_name) in [
            (Stage::SyncReconnect, "SYNC_RECONNECT"),
            (Stage::SyncCurrentReadback, "SYNC_CURRENT_READBACK"),
            (Stage::SyncSnapshot, "SYNC_SNAPSHOT"),
            (Stage::SyncAdmission, "SYNC_ADMISSION"),
            (Stage::SyncWriteAdmission, "SYNC_WRITE_ADMISSION"),
            (Stage::SyncContainerWrite, "SYNC_CONTAINER_WRITE"),
            (Stage::SyncPublish, "SYNC_PUBLISH"),
            (Stage::SyncUploadAuthorization, "SYNC_UPLOAD_AUTHORIZATION"),
            (Stage::SyncObjectPut, "SYNC_OBJECT_PUT"),
            (Stage::SyncObjectVerify, "SYNC_OBJECT_VERIFY"),
            (Stage::SyncCommitRequest, "SYNC_COMMIT_REQUEST"),
            (Stage::SyncCommitObserve, "SYNC_COMMIT_OBSERVE"),
            (Stage::SyncOwnershipCheck, "SYNC_OWNERSHIP_CHECK"),
            (Stage::SyncRetirementAdmission, "SYNC_RETIREMENT_ADMISSION"),
            (Stage::GenerationFetchVerify, "GENERATION_FETCH_VERIFY"),
            (Stage::GenerationHttpHeaders, "GENERATION_HTTP_HEADERS"),
            (Stage::GenerationHttpBodyWait, "GENERATION_HTTP_BODY_WAIT"),
            (Stage::GenerationSinkWrite, "GENERATION_SINK_WRITE"),
            (Stage::GenerationSpoolFlush, "GENERATION_SPOOL_FLUSH"),
            (Stage::GenerationSpoolReadback, "GENERATION_SPOOL_READBACK"),
            (Stage::GenerationSha256Open, "GENERATION_SHA256_OPEN"),
            (
                Stage::GenerationMetadataVerify,
                "GENERATION_METADATA_VERIFY",
            ),
            (
                Stage::GenerationSha256StreamCopy,
                "GENERATION_SHA256_STREAM_COPY",
            ),
            (Stage::GenerationObjectRecheck, "GENERATION_OBJECT_RECHECK"),
            (
                Stage::GenerationNativeMaterialize,
                "GENERATION_NATIVE_MATERIALIZE",
            ),
            (Stage::SyncColdCompare, "SYNC_COLD_COMPARE"),
        ] {
            let encoded = serde_json::to_string(&stage)?;
            assert_eq!(encoded, format!("\"{wire_name}\""));
            assert_eq!(serde_json::from_str::<Stage>(&encoded)?, stage);
        }
        assert!(serde_json::from_str::<Stage>("\"GENERATION_OBJECT_URL\"").is_err());
        Ok(())
    }

    #[test]
    fn completed_timing_subphases_cannot_confirm_a_cloud_save() {
        let operation = "op_00000001_0000000000000001";
        let records = [
            observed(
                operation,
                Stage::LocalUnsynced,
                Outcome::Observed,
                Cloud::NotConfirmed,
                Cause::None,
            ),
            observed(
                operation,
                Stage::SyncPublish,
                Outcome::Succeeded,
                Cloud::Unknown,
                Cause::None,
            ),
            observed(
                operation,
                Stage::SyncCommitRequest,
                Outcome::Succeeded,
                Cloud::Unknown,
                Cause::None,
            ),
            observed(
                operation,
                Stage::GenerationSha256StreamCopy,
                Outcome::Succeeded,
                Cloud::Unknown,
                Cause::None,
            ),
            observed(
                operation,
                Stage::SyncColdCompare,
                Outcome::Succeeded,
                Cloud::Unknown,
                Cause::None,
            ),
        ];
        let summary = latest_operation_summary(&records);
        assert!(summary.contains(
            "LATEST_OPERATION_STATUS=CLOUD_NOT_CONFIRMED_LOCAL_DATA_RETAINED_OR_UNPROVEN"
        ));
        assert!(summary.contains("NEXT_STEP=PRESERVE_LOCAL_CHECK_NETWORK_THEN_OWNED_SYNC"));
    }

    #[test]
    fn latest_operation_summary_uses_only_its_own_exact_cloud_witness() {
        let old = "op_00000001_0000000000000001";
        let fresh = "op_00000002_0000000000000002";
        let records = [
            observed(
                old,
                Stage::CloudSaveConfirmed,
                Outcome::Succeeded,
                Cloud::CommittedExact,
                Cause::None,
            ),
            observed(
                fresh,
                Stage::LocalUnsynced,
                Outcome::Observed,
                Cloud::Unknown,
                Cause::None,
            ),
            observed(
                fresh,
                Stage::Transport,
                Outcome::Failed,
                Cloud::Unknown,
                Cause::NetworkConnect,
            ),
            observed(
                fresh,
                Stage::CloudSaveAttempt,
                Outcome::Unconfirmed,
                Cloud::NotConfirmed,
                Cause::CloudSaveFailed,
            ),
            observed(
                fresh,
                Stage::OpenRequested,
                Outcome::Observed,
                Cloud::Unknown,
                Cause::None,
            ),
        ];
        let summary = latest_operation_summary(&records);
        assert!(summary.contains(
            "LATEST_OPERATION_STATUS=CLOUD_NOT_CONFIRMED_LOCAL_DATA_RETAINED_OR_UNPROVEN"
        ));
        assert!(summary.contains("LATEST_FAILURE_STAGE=Transport;CAUSE=NetworkConnect"));
        assert!(summary.contains("PRESERVE_LOCAL_CHECK_NETWORK_THEN_OWNED_SYNC"));
        assert!(!summary.contains("EXACT_CLOUD_SAVE_OBSERVED"));

        let confirmed = [
            observed(
                fresh,
                Stage::LocalUnsynced,
                Outcome::Observed,
                Cloud::Unknown,
                Cause::None,
            ),
            observed(
                fresh,
                Stage::CloudSaveConfirmed,
                Outcome::Succeeded,
                Cloud::CommittedExact,
                Cause::None,
            ),
            observed(
                fresh,
                Stage::OpenRequested,
                Outcome::Observed,
                Cloud::Unknown,
                Cause::None,
            ),
        ];
        let summary = latest_operation_summary(&confirmed);
        assert!(summary.contains("LATEST_OPERATION_STATUS=EXACT_CLOUD_SAVE_OBSERVED"));
        assert!(summary.contains("AUTHORITY=OBSERVATION_ONLY"));

        let newer_open = [
            confirmed[1].clone(),
            observed(
                old,
                Stage::OpenRequested,
                Outcome::Started,
                Cloud::Unknown,
                Cause::None,
            ),
        ];
        assert!(
            latest_operation_summary(&newer_open)
                .contains("LATEST_OPERATION_STATUS=IN_PROGRESS_OR_UNPROVEN")
        );
    }

    #[test]
    fn post_save_unconfirmed_ownership_preserves_receipt_and_safe_next_step() {
        let operation = "op_00000001_0000000000000001";
        let records = [
            observed(
                operation,
                Stage::CloudSaveConfirmed,
                Outcome::Succeeded,
                Cloud::CommittedExact,
                Cause::None,
            ),
            observed(
                operation,
                Stage::SyncOwnershipCheck,
                Outcome::Unconfirmed,
                Cloud::CommittedExact,
                Cause::CoordinatorUncertain,
            ),
        ];
        let summary = latest_operation_summary(&records);
        assert!(summary.contains("LATEST_OPERATION_STATUS=EXACT_CLOUD_SAVE_OBSERVED"));
        assert!(summary.contains("NEXT_STEP=CHECK_CLOUD_OWNERSHIP"));
    }

    #[test]
    fn post_save_cold_proof_deferral_preserves_confirmed_save_receipt() {
        let operation = "op_00000001_0000000000000001";
        let records = [
            observed(
                operation,
                Stage::CloudSaveConfirmed,
                Outcome::Succeeded,
                Cloud::CommittedExact,
                Cause::None,
            ),
            observed(
                operation,
                Stage::SyncColdProof,
                Outcome::Started,
                Cloud::CommittedExact,
                Cause::None,
            ),
            observed(
                operation,
                Stage::SyncColdProof,
                Outcome::Unconfirmed,
                Cloud::CommittedExact,
                Cause::DownloadFailed,
            ),
        ];
        let summary = latest_operation_summary(&records);
        assert!(summary.contains("LATEST_OPERATION_STATUS=EXACT_CLOUD_SAVE_OBSERVED"));
        assert!(summary.contains("LATEST_FAILURE_STAGE=SyncColdProof;CAUSE=DownloadFailed"));
        assert!(summary.contains("NEXT_STEP=NORMAL_NEXT_OPEN"));
    }

    #[test]
    fn reconnect_diagnostic_does_not_claim_save_or_keep_waiting_after_readback() {
        let operation = "op_00000001_0000000000000001";
        let mut records = vec![
            observed(
                operation,
                Stage::LocalUnsynced,
                Outcome::Observed,
                Cloud::NotConfirmed,
                Cause::None,
            ),
            observed(
                operation,
                Stage::SyncReconnect,
                Outcome::Started,
                Cloud::NotConfirmed,
                Cause::None,
            ),
        ];
        assert!(latest_operation_summary(&records).contains("WAITING_FOR_SAVE_CONNECTION"));
        records.push(observed(
            operation,
            Stage::SyncReconnect,
            Outcome::Succeeded,
            Cloud::NotConfirmed,
            Cause::None,
        ));
        let summary = latest_operation_summary(&records);
        assert!(!summary.contains("WAITING_FOR_SAVE_CONNECTION"));
        assert!(!summary.contains("EXACT_CLOUD_SAVE_OBSERVED"));
        records.push(observed(
            operation,
            Stage::CloudSaveConfirmed,
            Outcome::Succeeded,
            Cloud::CommittedExact,
            Cause::None,
        ));
        assert!(latest_operation_summary(&records).contains("EXACT_CLOUD_SAVE_OBSERVED"));
    }

    #[test]
    fn latest_open_failure_keeps_the_first_run_identity_phase_over_generic_wrapper() {
        let invocation = "op_00000001_0000000000000001";
        let records = [
            observed(
                invocation,
                Stage::CamouhostIdentity,
                Outcome::Started,
                Cloud::Unknown,
                Cause::None,
            ),
            observed(
                invocation,
                Stage::CamouhostIdentity,
                Outcome::Failed,
                Cloud::Unknown,
                Cause::RuntimeUnexpected,
            ),
            observed(
                invocation,
                Stage::OpenRequested,
                Outcome::Failed,
                Cloud::Unknown,
                Cause::BrowserIdentityPreparationFailed,
            ),
        ];
        let summary = latest_operation_summary(&records);
        assert!(summary.contains("LATEST_OPERATION_STATUS=OPEN_FAILED"));
        assert!(summary.contains("LATEST_FAILURE_STAGE=CamouhostIdentity;CAUSE=RuntimeUnexpected"));
        assert!(!summary.contains("EXACT_CLOUD_SAVE_OBSERVED"));
    }

    #[test]
    fn duplicate_open_reports_existing_operation_without_cloud_authority()
    -> Result<(), serde_json::Error> {
        let cause = Cause::BrowserOperationInProgress;
        let serialized = serde_json::to_string(&cause)?;
        assert_eq!(serialized, "\"BROWSER_OPERATION_IN_PROGRESS\"");
        assert_eq!(serde_json::from_str::<Cause>(&serialized)?, cause);
        let record = observed(
            "op_00000001_0000000000000001",
            Stage::OpenRequested,
            Outcome::Failed,
            Cloud::Unknown,
            cause,
        );
        assert_eq!(
            next_safe_step(&record),
            "WAIT_FOR_EXISTING_PROFILE_OPERATION"
        );
        let summary = latest_operation_summary(&[record]);
        assert!(summary.contains("LATEST_OPERATION_STATUS=OPEN_BLOCKED_BY_EXISTING_OPERATION"));
        assert!(summary.contains("AUTHORITY=OBSERVATION_ONLY"));
        assert!(!summary.contains("EXACT_CLOUD_SAVE_OBSERVED"));
        Ok(())
    }

    #[test]
    fn identity_failure_has_a_closed_safe_wire_cause() -> Result<(), serde_json::Error> {
        let serialized = serde_json::to_string(&Cause::BrowserIdentityPreparationFailed)?;
        assert_eq!(serialized, "\"BROWSER_IDENTITY_PREPARATION_FAILED\"");
        assert_eq!(
            serde_json::from_str::<Cause>(&serialized)?,
            Cause::BrowserIdentityPreparationFailed
        );
        Ok(())
    }

    #[test]
    fn cloud_restore_failure_has_a_closed_safe_wire_cause() -> Result<(), serde_json::Error> {
        let serialized = serde_json::to_string(&Cause::CloudRestoreUnavailable)?;
        assert_eq!(serialized, "\"CLOUD_RESTORE_UNAVAILABLE\"");
        assert_eq!(
            serde_json::from_str::<Cause>(&serialized)?,
            Cause::CloudRestoreUnavailable
        );
        Ok(())
    }

    #[test]
    fn transport_failure_is_typed_bounded_and_non_authoritative()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = test_root()?;
        record_transport_failure_at(
            &root,
            TransportOperation::GenerationPut,
            Some("corr_test_123"),
            Some(403),
            Some(0),
            Cause::NetworkHttp,
            20,
        );
        record_transport_failure_at(
            &root,
            TransportOperation::Machine,
            Some("https://invalid/?secret=canary"),
            None,
            None,
            Cause::NetworkDns,
            15,
        );
        let report = report_at(&root);
        assert!(report.contains(
            "HTTP_OPERATION=GenerationPut;CORRELATION=corr_test_123;STATUS=403;BYTES_OBSERVED=0"
        ));
        assert!(report.contains("CAUSE=NetworkDns"));
        assert!(report.contains("CLOUD=Unknown"));
        assert!(!report.contains("canary"));
        assert!(!report.contains("EXACT_SAVED_BY_OWNER"));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn observed_native_disconnects_have_safe_distinct_transport_codes()
    -> Result<(), Box<dyn std::error::Error>> {
        let cases = [
            (Cause::NetworkConnectionReset, "NETWORK_CONNECTION_RESET"),
            (
                Cause::NetworkConnectionAborted,
                "NETWORK_CONNECTION_ABORTED",
            ),
            (Cause::NetworkBrokenPipe, "NETWORK_BROKEN_PIPE"),
            (Cause::NetworkUnexpectedEof, "NETWORK_UNEXPECTED_EOF"),
        ];
        for (cause, wire) in cases {
            let json = serde_json::to_string(&cause)?;
            assert_eq!(json, format!("\"{wire}\""));
            assert_eq!(serde_json::from_str::<Cause>(&json)?, cause);
        }
        let root = test_root()?;
        record_transport_failure_at(
            &root,
            TransportOperation::GenerationPut,
            None,
            None,
            None,
            Cause::NetworkConnectionReset,
            3592,
        );
        let report = report_at(&root);
        assert!(report.contains("CAUSE=NetworkConnectionReset"));
        assert!(report.contains("HTTP_OPERATION=GenerationPut"));
        assert!(report.contains(
            "CORRELATION=NOT_AVAILABLE;STATUS=NOT_AVAILABLE;BYTES_OBSERVED=NOT_AVAILABLE"
        ));
        assert!(report.contains("CLOUD=Unknown"));
        assert!(!report.contains("EXACT_SAVED_BY_OWNER"));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn confirmed_launch_lease_conflict_is_typed_without_sensitive_details()
    -> Result<(), Box<dyn std::error::Error>> {
        let serialized = serde_json::to_string(&Cause::CoordinatorLeaseConflict)?;
        assert_eq!(serialized, "\"COORDINATOR_LEASE_CONFLICT\"");
        assert_eq!(
            serde_json::from_str::<Cause>(&serialized)?,
            Cause::CoordinatorLeaseConflict
        );

        let root = test_root()?;
        record_at(
            &root,
            Stage::OpenRequested,
            Outcome::Failed,
            Cloud::Unknown,
            Cause::CoordinatorLeaseConflict,
            1,
        );
        let report = report_at(&root);
        assert!(report.contains("CoordinatorLeaseConflict"));
        assert!(report.contains("LOCAL_OBSERVATIONS_ONLY"));
        assert!(!report.contains(&root.to_string_lossy().to_string()));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn local_delete_cloud_refusal_has_one_safe_serialized_cause()
    -> Result<(), Box<dyn std::error::Error>> {
        let serialized = serde_json::to_string(&Cause::LocalDeleteCloudUnconfirmed)?;
        assert_eq!(serialized, "\"LOCAL_DELETE_CLOUD_UNCONFIRMED\"");
        assert_eq!(
            serde_json::from_str::<Cause>(&serialized)?,
            Cause::LocalDeleteCloudUnconfirmed
        );

        let root = test_root()?;
        record_at(
            &root,
            Stage::LocalDelete,
            Outcome::Failed,
            Cloud::Unknown,
            Cause::LocalDeleteCloudUnconfirmed,
            1,
        );
        let report = report_at(&root);
        assert!(report.contains("LocalDeleteCloudUnconfirmed"));
        assert!(!report.contains("BrowserUnavailable"));
        assert!(report.contains("LOCAL_OBSERVATIONS_ONLY"));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn installed_report_keeps_camouhost_launch_phase_and_safe_failure_category()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = test_root()?;
        record_at(
            &root,
            Stage::CamouhostSdkEnter,
            Outcome::Observed,
            Cloud::Unknown,
            Cause::None,
            12,
        );
        record_at(
            &root,
            Stage::CamouhostLaunch,
            Outcome::Failed,
            Cloud::Unknown,
            Cause::RuntimeTimeout,
            1200,
        );
        let report = report_at(&root);
        assert!(report.contains("CamouhostSdkEnter"));
        assert!(report.contains("CamouhostLaunch"));
        assert!(report.contains("RuntimeTimeout"));
        assert!(!report.contains(&root.to_string_lossy().to_string()));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn typed_report_survives_restart_and_does_not_replay_owner_state()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = test_root()?;
        record_at(
            &root,
            Stage::LocalUnsynced,
            Outcome::Unconfirmed,
            Cloud::NotConfirmed,
            Cause::None,
            7,
        );
        record_at(
            &root,
            Stage::CloudSaveConfirmed,
            Outcome::Succeeded,
            Cloud::CommittedExact,
            Cause::None,
            9,
        );
        let text = report_at(&root);
        assert!(text.contains("LocalUnsynced"));
        assert!(text.contains("CloudSaveConfirmed"));
        assert!(text.contains("LOCAL_OBSERVATIONS_ONLY"));
        assert!(!text.contains(&root.to_string_lossy().to_string()));
        assert_eq!(text, report_at(&root));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn corrupted_and_untrusted_files_are_never_echoed() -> Result<(), Box<dyn std::error::Error>> {
        let root = test_root()?;
        record_at(
            &root,
            Stage::OpenRequested,
            Outcome::Started,
            Cloud::Unknown,
            Cause::None,
            0,
        );
        let directory = root.join(DIRECTORY);
        fs::write(
            directory.join("event-0000000000000001-fake.json"),
            b"https://secret.invalid/?token=top_secret profile_bytes cookie",
        )?;
        let output = report_at(&root);
        for leak in [
            "secret.invalid",
            "top_secret",
            "profile_bytes",
            "cookie",
            root.to_str().ok_or("path unavailable")?,
        ] {
            assert!(!output.contains(leak));
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn untrusted_records_never_admit_unknown_fields_or_secret_urls()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = test_root()?;
        let directory = root.join(DIRECTORY);
        fs::create_dir(&directory)?;
        // Even a plausible event file cannot smuggle arbitrary fields into a
        // typed diagnostic. Production never deserializes it into owner state.
        let malicious = serde_json::json!({
            "schema_version": 1,
            "time_unix_ms": unix_ms().ok_or("clock unavailable")?,
            "operation_id": operation_id(),
            "stage": "CLOUD_SAVE_CONFIRMED",
            "outcome": "SUCCEEDED",
            "cloud": "COMMITTED_EXACT",
            "cause": "NONE",
            "duration_ms": 100,
            "private_url": "https://private.invalid/?token=secret",
        });
        let timestamp = malicious["time_unix_ms"]
            .as_u64()
            .ok_or("fixture timestamp missing")?;
        let name = format!("event-{timestamp:016x}-00000001-0000000000000000.json");
        fs::write(directory.join(name), serde_json::to_vec(&malicious)?)?;
        let report = report_at(&root);
        assert!(!report.contains("private.invalid"));
        assert!(!report.contains("CLOUD_SAVE_CONFIRMED"));
        assert!(report.contains("REPORT_AUTHORITY=LOCAL_OBSERVATIONS_ONLY"));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn read_only_report_does_not_create_or_repair_any_state()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!(
            "bridge-report-no-state-{}-{}",
            std::process::id(),
            TEST_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root)?;
        let report = report_at(&root);
        assert!(report.contains("LAST_OBSERVED_RUNTIME_IDENTITY=NOT_OBSERVED"));
        assert!(!root.join("state").exists());
        assert!(!root.join(DIRECTORY).exists());
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn reporting_pending_local_never_claims_cloud_commit_or_authorized_retry()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = test_root()?;
        record_at(
            &root,
            Stage::LocalUnsynced,
            Outcome::Unconfirmed,
            Cloud::NotConfirmed,
            Cause::None,
            42,
        );
        let report = report_at(&root);
        assert!(report.contains("LOCAL=LOCAL_UNSYNCED_RETAINED"));
        assert!(report.contains(
            "LATEST_OPERATION_STATUS=CLOUD_NOT_CONFIRMED_LOCAL_DATA_RETAINED_OR_UNPROVEN"
        ));
        assert!(report.contains("PRESERVE_LOCAL_WAIT_FOR_OWNED_RECOVERY"));
        assert!(!report.contains("CLOUD=CommittedExact"));
        assert!(!report.contains("AUTHORIZATION_GRANTED"));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn diagnostic_directory_is_outside_strict_delivery_state_and_survives_open()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = test_root()?;
        fs::remove_dir(root.join("state"))?;
        let before =
            crate::windows_delivery_store::DeliveryStateStore::initialize(root.join("state"))?;
        let original_revision = before.revision();
        record_at(
            &root,
            Stage::OpenRequested,
            Outcome::Started,
            Cloud::Unknown,
            Cause::None,
            0,
        );
        assert!(root.join(DIRECTORY).is_dir());
        assert!(!root.join("state").join(DIRECTORY).exists());
        let _report = report_at(&root);
        let after = crate::windows_delivery_store::DeliveryStateStore::open(root.join("state"))?;
        assert_eq!(after.revision(), original_revision);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn last_verified_runtime_is_observation_only_and_rejects_forged_identity()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = test_root()?;
        let runtime_id = format!("runtime-bundle-v3-sha256-{}", "a".repeat(64));
        assert!(valid_runtime_release_id(&runtime_id));
        assert!(!valid_runtime_release_id("https://private.invalid/secret"));
        let recorded = try_record(
            &root,
            Stage::RuntimeIdentityObserved,
            Outcome::Observed,
            Cloud::Unknown,
            Cause::None,
            0,
            ObservationExtra::VerifiedRuntime {
                sequence: 534,
                release_id: &runtime_id,
            },
        );
        assert_eq!(recorded, Some(()));
        let report = report_at(&root);
        assert!(report.contains("LAST_OBSERVED_RELEASE_SEQUENCE=534"));
        assert!(report.contains(&runtime_id));
        assert!(!report.contains("CURRENT_RUNTIME_IDENTITY="));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_private_file_is_never_read_or_deleted() -> Result<(), Box<dyn std::error::Error>>
    {
        use std::os::unix::fs::symlink;
        let root = test_root()?;
        let private = root.join("private-user-data");
        fs::write(&private, b"https://private.invalid/?token=secret")?;
        let timestamp = unix_ms().ok_or("clock unavailable")?;
        let linked_event = root.join(DIRECTORY).join(format!(
            "event-{timestamp:016x}-00000001-0000000000000000.json",
        ));
        fs::create_dir(root.join(DIRECTORY))?;
        symlink(&private, &linked_event)?;
        record_at(
            &root,
            Stage::OpenRequested,
            Outcome::Started,
            Cloud::Unknown,
            Cause::None,
            0,
        );
        let report = report_at(&root);
        assert!(!report.contains("private.invalid"));
        assert!(private.is_file());
        assert!(linked_event.is_symlink());
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn report_is_bounded_and_ignores_symlink_or_missing_state()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = test_root()?;
        for _ in 0..100 {
            record_at(
                &root,
                Stage::BrowserPreflight,
                Outcome::Observed,
                Cloud::Unknown,
                Cause::None,
                1,
            );
        }
        let text = report_at(&root);
        assert!(text.len() <= MAX_REPORT_BYTES);
        // The fixed three-line latest-operation summary adds bounded context,
        // without increasing the existing 48-event or 20 KiB limits.
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with("LATEST_"))
                .count(),
            3
        );
        assert!(text.lines().count() <= MAX_EVENTS + 5 + 3);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
