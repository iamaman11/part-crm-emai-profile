//! Automatic first-open preparation. Reuses the snapshot, cipher, immutable upload and launch owners.
#[cfg(test)]
use crate::browser_execution::{persist_browser_identity, persist_materialization_binding};
#[cfg(test)]
use crate::generation_snapshot::encode_workspace_snapshot;
use crate::generation_snapshot::{
    ClosedProfileEncryptedStream, digest_closed_workspace_streaming, retire_pending_object,
    seal_closed_workspace_streaming,
};
use crate::local_profile::{
    BridgeWorkspaceLock, GenerationWorkspace, MaterializationRoot, PendingSyncDescriptor,
};
#[cfg(test)]
use crate::runtime_bundle::{ApprovedRuntimeBundle, RuntimeBundleSelectionPort};
use crate::shipping_control_plane::{
    MachineHttpMethod, MachineHttpPort, MachineHttpResponse, write_admission_from_response,
};
#[cfg(test)]
use crate::shipping_generation_save::SignedGenerationObjectPutPort;
use crate::shipping_generation_save::{
    GenerationUploadAuthorization, SignedGenerationObjectStreamPutPort,
};
use crate::shipping_generation_successor_control::decode_upload_authorization;
use bridge_domain::{BridgePortError, ClaimUri};
#[cfg(test)]
use browser_execution_domain::{BrowserIdentityManifest, MaterializationBinding};
use control_plane_contract::generation_initialization_api::{
    InitialGenerationCommitted, InitialGenerationPrepared, InitialGenerationRequest as Request,
    InitialGenerationWriter,
};
use control_plane_contract::profile_generation_api::BridgeGenerationUploadCapabilityResponse;
#[cfg(any(windows, test))]
use control_plane_contract::profile_generation_api::{
    BRIDGE_PROFILE_OPEN_READBACK_PATH_TEMPLATE, BridgeProfileOpenReadback, ProfileStatusDto,
};
#[cfg(test)]
use encrypted_generation_domain::{
    GenerationIdentity, GenerationMetadata, PlaintextDigest, seal_generation,
};
use profile_platform_primitives::{
    ActorContext, ActorId, CorrelationId, DeviceId, GenerationId, ProfileId, TenantId,
};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const INITIAL_OPEN_URI_PREFIX: &str = "profilebridge://open/v2/";
pub const SAVE_STATUS_URI_PREFIX: &str = "profilebridge://save-status/v1/";
static SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InitialProfileStatus {
    Draft,
    Ready,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InitialProfileOpen {
    pub tenant_id: TenantId,
    pub actor_id: ActorId,
    pub profile_id: ProfileId,
    pub expected_version: u64,
    pub status: InitialProfileStatus,
}
#[cfg(any(windows, test))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum OpenCurrentAuthority {
    Draft {
        version: u64,
    },
    Ready {
        generation: GenerationId,
        version: u64,
        device_authorized: bool,
    },
}

#[cfg(any(windows, test))]
pub(crate) fn read_open_current<T: MachineHttpPort>(
    intent: &InitialProfileOpen,
    transport: &mut T,
) -> Result<OpenCurrentAuthority, InitialProfileError> {
    let path = BRIDGE_PROFILE_OPEN_READBACK_PATH_TEMPLATE
        .replace("{tenantId}", intent.tenant_id.as_str())
        .replace("{profileId}", intent.profile_id.as_str());
    let correlation = CorrelationId::parse(format!(
        "corr_open_readback_{}_{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ))
    .map_err(|_| InitialProfileError::Authorization)?;
    let response = transport
        .request(MachineHttpMethod::Get, &path, &correlation, None)
        .map_err(|_| InitialProfileError::Authorization)?;
    let observed: BridgeProfileOpenReadback = decode(response)?;
    if observed.profile_id != intent.profile_id.as_str()
        || observed.profile_version == 0
        || observed.profile_version >= i64::MAX as u64
    {
        return Err(InitialProfileError::Authorization);
    }
    let version = observed.profile_version;
    match (
        observed.status,
        observed.generation_id,
        observed.device_authorized,
    ) {
        (ProfileStatusDto::Draft, None, false) => Ok(OpenCurrentAuthority::Draft { version }),
        (ProfileStatusDto::Ready, Some(id), device_authorized) => Ok(OpenCurrentAuthority::Ready {
            generation: GenerationId::parse(id).map_err(|_| InitialProfileError::Authorization)?,
            version,
            device_authorized,
        }),
        _ => Err(InitialProfileError::Authorization),
    }
}

impl InitialProfileOpen {
    pub fn parse(uri: &str) -> Result<Self, BridgePortError> {
        Self::parse_for_prefix(uri, INITIAL_OPEN_URI_PREFIX)
    }

    pub fn parse_save_status(uri: &str) -> Result<Self, BridgePortError> {
        Self::parse_for_prefix(uri, SAVE_STATUS_URI_PREFIX)
    }

    fn parse_for_prefix(uri: &str, prefix: &str) -> Result<Self, BridgePortError> {
        let rest = uri
            .strip_prefix(prefix)
            .ok_or(BridgePortError::InvalidResponse)?;
        let parts: Vec<_> = rest.split('/').collect();
        if parts.len() != 5
            || !parts[3].bytes().all(|c| c.is_ascii_digit())
            || parts[3].starts_with('0')
        {
            return Err(BridgePortError::InvalidResponse);
        }
        let expected_version = parts[3]
            .parse::<u64>()
            .map_err(|_| BridgePortError::InvalidResponse)?;
        let status = match parts[4] {
            "DRAFT" => InitialProfileStatus::Draft,
            "READY" => InitialProfileStatus::Ready,
            _ => return Err(BridgePortError::InvalidResponse),
        };
        if expected_version == 0 || expected_version >= i64::MAX as u64 {
            return Err(BridgePortError::InvalidResponse);
        }
        Ok(Self {
            tenant_id: TenantId::parse(parts[0]).map_err(|_| BridgePortError::InvalidResponse)?,
            actor_id: ActorId::parse(parts[1]).map_err(|_| BridgePortError::InvalidResponse)?,
            profile_id: ProfileId::parse(parts[2]).map_err(|_| BridgePortError::InvalidResponse)?,
            expected_version,
            status,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InitialProfileError {
    Authorization,
    LeaseConflict,
    ServerRejected,
    RuntimeBundle,
    Runtime,
    Snapshot,
    ContainerWrite,
    Upload,
    Commit,
    SavedRecovery,
}

impl core::fmt::Display for InitialProfileError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Authorization => "profile Sync authorization was not confirmed",
            Self::LeaseConflict => {
                "confirmed Coordinator lease conflict; local unsynced browser data preserved"
            }
            Self::ServerRejected => {
                "server rejected the profile transition; preserve local data for verified recovery"
            }
            Self::RuntimeBundle | Self::Runtime => "installed runtime is unavailable",
            Self::Snapshot => "closed local snapshot could not be verified",
            Self::ContainerWrite => "generation encryption could not be verified",
            Self::Upload => "cloud object upload was not confirmed",
            Self::Commit => "cloud CURRENT Commit was not confirmed",
            Self::SavedRecovery => "cloud Commit may have succeeded; preserve local dirty evidence",
        })
    }
}

impl std::error::Error for InitialProfileError {}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn post<T: MachineHttpPort>(
    transport: &mut T,
    path: &str,
    request: &impl serde::Serialize,
) -> Result<MachineHttpResponse, InitialProfileError> {
    let body = serde_json::to_vec(request).map_err(|_| InitialProfileError::Authorization)?;
    let id = CorrelationId::parse(format!(
        "corr_initial_{}",
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ))
    .map_err(|_| InitialProfileError::Authorization)?;
    let response = transport
        .request(MachineHttpMethod::PostJson, path, &id, Some(&body))
        .map_err(|_| InitialProfileError::Authorization)?;
    // This existing bounded parser accepts only exact, request-correlated
    // server problem codes. Do not turn an unknown 409 into a claimed conflict.
    if response.status() == 409 {
        let problem = crate::shipping_control_plane::safe_machine_problem_code(&response, &id);
        eprintln!(
            "BRIDGE_INITIALIZATION_MACHINE_REFUSAL;status=409;problem={}",
            problem.unwrap_or("unverified")
        );
        match problem {
            Some("lease_conflict") => return Err(InitialProfileError::LeaseConflict),
            Some("version_conflict" | "invalid_state" | "replay_rejected") => {
                return Err(InitialProfileError::ServerRejected);
            }
            _ => {} // No authenticated terminal verdict: preserve uncertain recovery.
        }
    }
    Ok(response)
}
fn decode<D: serde::de::DeserializeOwned>(
    response: MachineHttpResponse,
) -> Result<D, InitialProfileError> {
    if response.status() != 200 || response.body().len() > 16_384 {
        return Err(InitialProfileError::Authorization);
    }
    serde_json::from_slice(response.body()).map_err(|_| InitialProfileError::Authorization)
}

#[cfg(windows)]
pub(crate) fn request_draft_open<T: MachineHttpPort>(
    intent: &InitialProfileOpen,
    transport: &mut T,
) -> Result<profile_platform_primitives::LaunchIntentId, InitialProfileError> {
    use control_plane_contract::profile_generation_api::{
        BRIDGE_PROFILE_DRAFT_OPEN_PATH_TEMPLATE, BridgeDraftOpenRequest, BridgeDraftOpenResponse,
    };
    if intent.status != InitialProfileStatus::Draft {
        return Err(InitialProfileError::Authorization);
    }
    let path = BRIDGE_PROFILE_DRAFT_OPEN_PATH_TEMPLATE
        .replace("{tenantId}", intent.tenant_id.as_str())
        .replace("{profileId}", intent.profile_id.as_str());
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| InitialProfileError::Authorization)?
        .as_nanos();
    let attempt_id = format!(
        "launch_draft_{}_{}_{}",
        std::process::id(),
        stamp,
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let observed: BridgeDraftOpenResponse = decode(post(
        transport,
        &path,
        &BridgeDraftOpenRequest {
            profile_version: intent.expected_version,
            attempt_id,
        },
    )?)?;
    if observed.profile_id != intent.profile_id.as_str()
        || observed.profile_version != intent.expected_version
    {
        return Err(InitialProfileError::Authorization);
    }
    profile_platform_primitives::LaunchIntentId::parse(observed.launch_intent_id)
        .map_err(|_| InitialProfileError::Authorization)
}

/// Reuse the existing authenticated server Prepare owner for both DRAFT
/// initialization and a NEW claim for server-selected READY. This stage
/// cannot create local Firefox files or encrypted cloud generations.
fn prepare_initial_or_ready_launch<T: MachineHttpPort>(
    intent: &InitialProfileOpen,
    actor: &ActorContext,
    device: &DeviceId,
    transport: &mut T,
) -> Result<(GenerationId, InitialGenerationPrepared), InitialProfileError> {
    if actor.actor_id() != &intent.actor_id || actor.tenant_scope().tenant_id() != &intent.tenant_id
    {
        return Err(InitialProfileError::Authorization);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| InitialProfileError::Authorization)?
        .as_nanos();
    let identity = format!(
        "{}:{}:{}:{}",
        device.as_str(),
        now,
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let generation = GenerationId::parse(format!(
        "generation_{}",
        hex(&Sha256::digest(identity.as_bytes()))
    ))
    .map_err(|_| InitialProfileError::Authorization)?;
    let path = format!(
        "/bridge/v1/tenants/{}/profiles/{}/generation-initialization",
        intent.tenant_id.as_str(),
        intent.profile_id.as_str()
    );
    let generation_id = generation.as_str().to_owned();
    let expected_profile_version = intent.expected_version;
    let prepared: InitialGenerationPrepared = decode(post(
        transport,
        &path,
        &Request::Prepare {
            generation_id: generation_id.clone(),
            expected_profile_version,
        },
    )?)?;
    Ok((generation, prepared))
}

/// Bounded continuation of the original user-triggered Open after exact
/// N->N+1 recovery. Only an authenticated server READY/Launch verdict
/// can issue a new claim; never enter DRAFT initialization or create N+2.
pub fn reauthorize_current_ready_generation<T: MachineHttpPort>(
    intent: &InitialProfileOpen,
    actor: &ActorContext,
    device: &DeviceId,
    transport: &mut T,
) -> Result<ClaimUri, InitialProfileError> {
    let (_, response) = prepare_initial_or_ready_launch(intent, actor, device, transport)?;
    match response {
        InitialGenerationPrepared::Launch { launch } => {
            ClaimUri::parse(&launch.launch_uri).map_err(|_| InitialProfileError::Authorization)
        }
        InitialGenerationPrepared::Initialize { .. } => Err(InitialProfileError::Authorization),
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn initialize<
    T: MachineHttpPort,
    U: SignedGenerationObjectPutPort,
    B: RuntimeBundleSelectionPort,
    F,
>(
    intent: &InitialProfileOpen,
    actor: &ActorContext,
    device: &DeviceId,
    root: &MaterializationRoot,
    materialize: F,
    bundles: &mut B,
    transport: &mut T,
    uploader: &mut U,
) -> Result<Option<ClaimUri>, InitialProfileError>
where
    F: FnOnce(
        &GenerationWorkspace,
        &ApprovedRuntimeBundle,
    ) -> Result<BrowserIdentityManifest, InitialProfileError>,
{
    let (generation, prepared) = prepare_initial_or_ready_launch(intent, actor, device, transport)?;
    let generation_id = generation.as_str().to_owned();
    let expected_profile_version = intent.expected_version;
    match prepared {
        InitialGenerationPrepared::Launch { launch } => {
            return ClaimUri::parse(&launch.launch_uri)
                .map(Some)
                .map_err(|_| InitialProfileError::Authorization);
        }
        InitialGenerationPrepared::Initialize {
            generation_id: observed,
            expected_profile_version: version,
        } if observed == generation_id && version == expected_profile_version => {}
        _ => return Err(InitialProfileError::Authorization),
    }
    #[cfg(windows)]
    let initial_started = std::time::Instant::now();
    let bundle = bundles
        .select_bundle()
        .map_err(|_| InitialProfileError::RuntimeBundle)?;
    #[cfg(windows)]
    eprintln!(
        "bridge_initial_phase name=runtime_integrity elapsed_ms={}",
        initial_started.elapsed().as_millis()
    );
    let workspace = root
        .create_generation(&intent.tenant_id, &intent.profile_id, &generation)
        .map_err(|_| InitialProfileError::Snapshot)?;
    // Local initialization owns an unpublished directory, not a fabricated coordinator lease.
    let writer = BridgeWorkspaceLock::acquire(&workspace, device, 1)
        .map_err(|_| InitialProfileError::Snapshot)?;
    let mut committed = false;
    let result = (|| {
        #[cfg(windows)]
        let identity_started = std::time::Instant::now();
        let browser_identity = materialize(&workspace, &bundle)?;
        #[cfg(windows)]
        eprintln!(
            "bridge_initial_phase name=browser_identity elapsed_ms={}",
            identity_started.elapsed().as_millis()
        );
        persist_browser_identity(&workspace, &browser_identity)
            .map_err(|_| InitialProfileError::Snapshot)?;
        let inventory = workspace
            .inventory()
            .map_err(|_| InitialProfileError::Snapshot)?;
        let plaintext = zeroize::Zeroizing::new(
            encode_workspace_snapshot(&workspace, &inventory)
                .map_err(|_| InitialProfileError::Snapshot)?,
        );
        if workspace
            .inventory()
            .map_err(|_| InitialProfileError::Snapshot)?
            != inventory
        {
            return Err(InitialProfileError::Snapshot);
        }
        let (container_digest, _receipt) = seal_upload_commit_initial(
            &intent.tenant_id,
            &intent.profile_id,
            &generation,
            expected_profile_version,
            &plaintext,
            transport,
            uploader,
        )?;
        committed = true;
        let binding = MaterializationBinding::new(
            intent.tenant_id.clone(),
            intent.profile_id.clone(),
            generation.clone(),
            container_digest,
            workspace
                .materialization_inventory_digest()
                .map_err(|_| InitialProfileError::SavedRecovery)?,
            browser_identity,
        )
        .map_err(|_| InitialProfileError::SavedRecovery)?;
        persist_materialization_binding(&workspace, &binding)
            .map_err(|_| InitialProfileError::SavedRecovery)?;
        Ok(None)
    })();
    let released = writer.release();
    if committed && (result.is_err() || released.is_err()) {
        // Cloud commit is authoritative, and local cleanup/binding persistence can fail later.
        // Retain local bytes and ambiguous locks for evidenced recovery, never delete them.
        return Err(InitialProfileError::SavedRecovery);
    }
    if released.is_err() {
        return Err(InitialProfileError::Snapshot);
    }
    result
}

/// The exact snapshot has committed. This is separate from the state of
/// newer native edits that may still require the next sequential Save.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClosedSaveProgress {
    CurrentConfirmed,
    NewerLocalEdits,
}

impl ClosedSaveProgress {
    pub(crate) const fn from_unchanged(unchanged: bool) -> Self {
        if unchanged {
            Self::CurrentConfirmed
        } else {
            Self::NewerLocalEdits
        }
    }
}

/// Exact local/network boundary shared by DRAFT and READY Save ownership.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClosedSnapshotBoundary {
    Sealed,
    PublicationFinished,
}

/// Retryable first Sync of a CLOSED local DRAFT. This is deliberately not
/// part of browser Open/Close, and uses the existing generation-initialization
/// Prepare -> Seal -> signed R2 PUT -> verified D1 Commit contract unchanged.
///
/// The stable local folder is never copied into another browser generation,
/// deleted or overwritten. A rejected/uncertain server effect leaves dirty
/// evidence intact; no speculative N+2 is generated.
#[allow(clippy::too_many_arguments)]
pub fn sync_closed_local_draft<T: MachineHttpPort, U: SignedGenerationObjectStreamPutPort>(
    intent: &InitialProfileOpen,
    actor: &ActorContext,
    device: &DeviceId,
    root: &MaterializationRoot,
    writer_authority: &InitialGenerationWriter,
    transport: &mut T,
    uploader: &mut U,
    handoff: &mut impl FnMut(ClosedSnapshotBoundary) -> Result<(), InitialProfileError>,
) -> Result<ClosedSaveProgress, InitialProfileError> {
    use crate::browser_execution::browser_writer_locks_absent;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    if intent.status != InitialProfileStatus::Draft
        || actor.tenant_scope().tenant_id() != &intent.tenant_id
        || actor.actor_id() != &intent.actor_id
    {
        return Err(InitialProfileError::Authorization);
    }
    let workspace = root
        .open_profile_current(&intent.tenant_id, &intent.profile_id)
        .map_err(|_| InitialProfileError::Snapshot)?;
    if workspace.base_generation_id().is_some()
        || workspace.profile_version() != intent.expected_version
    {
        return Err(InitialProfileError::Authorization);
    }
    let dirty = workspace.path().join(".local-unsynced");
    if fs::read(&dirty).map_err(|_| InitialProfileError::Snapshot)? != b"local-unsynced-v2" {
        return Err(InitialProfileError::Snapshot);
    }
    let path = format!(
        "/bridge/v1/tenants/{}/profiles/{}/generation-initialization",
        intent.tenant_id.as_str(),
        intent.profile_id.as_str(),
    );
    let stamp = || -> Result<u64, InitialProfileError> {
        let since_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| InitialProfileError::Snapshot)?;
        u64::try_from(since_epoch.as_millis()).map_err(|_| InitialProfileError::Snapshot)
    };
    let generation = workspace.generation_id().clone();
    let (encrypted, pending) = if let Some(pending) = workspace.pending_sync().cloned() {
        if pending.is_committed() || pending.candidate_generation_id() != &generation {
            return Err(InitialProfileError::SavedRecovery);
        }
        // Reuse the exact object even if the native browser has changed since
        // the first attempt. DRAFT has one fixed generation/object identity.
        let encrypted = ClosedProfileEncryptedStream::open_retained(&workspace, &pending, None)
            .map_err(|_| InitialProfileError::SavedRecovery)?
            .ok_or(InitialProfileError::SavedRecovery)?;
        (encrypted, pending)
    } else {
        let writer =
            BridgeWorkspaceLock::acquire_or_recover_interrupted(&workspace, device, stamp()?)
                .map_err(|_| InitialProfileError::Snapshot)?;
        let admission = (|| {
            if !matches!(browser_writer_locks_absent(&workspace), Ok(true)) {
                return Err(InitialProfileError::Snapshot);
            }
            let inventory = workspace
                .inventory()
                .map_err(|_| InitialProfileError::Snapshot)?;
            let (plaintext_bytes, digest) =
                digest_closed_workspace_streaming(&workspace, &inventory)
                    .map_err(|_| InitialProfileError::Snapshot)?;
            Ok((inventory, plaintext_bytes, digest))
        })();
        let released = writer.release().map_err(|_| InitialProfileError::Snapshot);
        let (inventory, plaintext_bytes, digest) = admission?;
        released?;

        let prepared: InitialGenerationPrepared = decode(post(
            transport,
            &path,
            &Request::Prepare {
                generation_id: generation.as_str().to_owned(),
                expected_profile_version: intent.expected_version,
            },
        )?)?;
        match prepared {
            InitialGenerationPrepared::Initialize {
                generation_id,
                expected_profile_version,
            } if generation_id == generation.as_str()
                && expected_profile_version == intent.expected_version => {}
            _ => return Err(InitialProfileError::Authorization),
        }
        let material = write_admission_from_response(post(
            transport,
            &path,
            &Request::WriteAdmission {
                writer: writer_authority.clone(),
                generation_id: generation.as_str().to_owned(),
                expected_profile_version: intent.expected_version,
                plaintext_digest: hex(&digest),
            },
        )?)
        .map_err(|_| InitialProfileError::ContainerWrite)?;

        // Re-acquire only while sealing the exact ORIGINAL closed folder;
        // network/Worker waits never hold the Firefox writer admission.
        let writer =
            BridgeWorkspaceLock::acquire_or_recover_interrupted(&workspace, device, stamp()?)
                .map_err(|_| InitialProfileError::Snapshot)?;
        let encrypted = (|| {
            if !matches!(browser_writer_locks_absent(&workspace), Ok(true)) {
                return Err(InitialProfileError::Snapshot);
            }
            let encrypted = seal_closed_workspace_streaming(
                &workspace,
                &inventory,
                &generation,
                None,
                material,
                plaintext_bytes,
                digest,
            )
            .map_err(|_| InitialProfileError::Snapshot)?;
            let pending = PendingSyncDescriptor::new(
                generation.clone(),
                encrypted.metadata_digest(),
                encrypted.container_digest(),
                encrypted.container_bytes(),
                digest,
                plaintext_bytes,
            )
            .map_err(|_| InitialProfileError::Snapshot)?;
            root.set_profile_current_pending_sync(&workspace, pending.clone())
                .map_err(|_| InitialProfileError::Snapshot)?;
            Ok((encrypted, pending))
        })();
        let released = writer.release().map_err(|_| InitialProfileError::Snapshot);
        let (encrypted, pending) = encrypted?;
        released?;
        (encrypted, pending)
    };

    handoff(ClosedSnapshotBoundary::Sealed)?;
    let publication = (|| -> Result<(), InitialProfileError> {
        let metadata_digest = hex(&encrypted.metadata_digest());
        let container_digest = hex(&encrypted.container_digest());
        let container_bytes = encrypted.container_bytes();
        let descriptor = Request::UploadCapability {
            writer: writer_authority.clone(),
            generation_id: generation.as_str().to_owned(),
            expected_profile_version: intent.expected_version,
            metadata_digest: metadata_digest.clone(),
            container_digest: container_digest.clone(),
            container_bytes,
        };
        use crate::user_diagnostics::report::{self, Stage};
        let started = std::time::Instant::now();
        let authorization: BridgeGenerationUploadCapabilityResponse =
            decode(post(transport, &path, &descriptor)?)?;
        let authorization = decode_upload_authorization::<core::convert::Infallible>(authorization)
            .map_err(|_| InitialProfileError::Upload)?;
        report::record_generation_phase(Stage::SyncUploadAuthorization, started);
        if let GenerationUploadAuthorization::UploadRequired(capability) = authorization {
            let mut sealed_file = encrypted
                .verified_file()
                .map_err(|_| InitialProfileError::Upload)?;
            let started = std::time::Instant::now();
            uploader
                .put_verified_stream(&capability, &mut sealed_file)
                .map_err(|_| InitialProfileError::Upload)?;
            report::record_generation_phase(Stage::SyncObjectPut, started);
        }
        // Worker re-verifies exact R2 BPGC descriptor before its atomic D1 CAS.
        let started = std::time::Instant::now();
        let receipt: InitialGenerationCommitted = decode(post(
            transport,
            &path,
            &Request::Commit {
                writer: writer_authority.clone(),
                generation_id: generation.as_str().to_owned(),
                expected_profile_version: intent.expected_version,
                metadata_digest,
                container_digest,
                container_bytes,
            },
        )?)
        .map_err(|_| InitialProfileError::Commit)?;
        if receipt.generation_id != generation.as_str()
            || receipt.profile_version != intent.expected_version + 1
        {
            return Err(InitialProfileError::Commit);
        }
        report::record_generation_phase(Stage::SyncCommitRequest, started);
        Ok(())
    })();
    // Even an unknown publication must stop accepting native reopens and
    // join any browser already admitted before local recovery can inspect it.
    handoff(ClosedSnapshotBoundary::PublicationFinished)?;
    publication?;

    // Commit was confirmed, but another browser may already have reopened.
    // A busy writer means recovery of local receipt is pending, never Saved.
    let current = root
        .open_profile_current(&intent.tenant_id, &intent.profile_id)
        .map_err(|_| InitialProfileError::SavedRecovery)?;
    let guard = BridgeWorkspaceLock::acquire_or_recover_interrupted(&current, device, stamp()?)
        .map_err(|_| InitialProfileError::SavedRecovery)?;
    let applied = (|| {
        if current.base_generation_id().is_some()
            || current.generation_id() != &generation
            || current.profile_version() != intent.expected_version
            || current.pending_sync() != Some(&pending)
            || !matches!(browser_writer_locks_absent(&current), Ok(true))
        {
            return Err(InitialProfileError::SavedRecovery);
        }
        finish_pending_sync_under_writer(root, &current, &pending)
    })();
    let unlocked = guard
        .release()
        .map_err(|_| InitialProfileError::SavedRecovery);
    let unchanged = applied?;
    unlocked?;
    Ok(ClosedSaveProgress::from_unchanged(unchanged))
}

/// Complete the existing local Sync checkpoint after the caller has
/// obtained the exclusive Bridge workspace lock. The marker is advanced only
/// after the exact cloud descriptor has been confirmed by the Sync owner.
pub(crate) fn finish_pending_sync_under_writer(
    root: &MaterializationRoot,
    workspace: &GenerationWorkspace,
    pending: &PendingSyncDescriptor,
) -> Result<bool, InitialProfileError> {
    use crate::browser_execution::browser_writer_locks_absent;
    use std::fs;

    if workspace.pending_sync() != Some(pending)
        || !matches!(browser_writer_locks_absent(workspace), Ok(true))
    {
        return Err(InitialProfileError::SavedRecovery);
    }
    let inventory = workspace
        .inventory()
        .map_err(|_| InitialProfileError::SavedRecovery)?;
    let (plaintext_bytes, plaintext_digest) =
        digest_closed_workspace_streaming(workspace, &inventory)
            .map_err(|_| InitialProfileError::SavedRecovery)?;
    let unchanged = plaintext_bytes == pending.plaintext_bytes()
        && plaintext_digest == *pending.plaintext_digest();

    let committed = if pending.is_committed() {
        workspace.clone()
    } else {
        root.mark_profile_current_pending_sync_committed(workspace)
            .map_err(|_| InitialProfileError::SavedRecovery)?
    };
    let dirty = committed.path().join(".local-unsynced");
    match fs::symlink_metadata(&dirty) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || fs::read(&dirty).map_err(|_| InitialProfileError::SavedRecovery)?
                    != b"local-unsynced-v2"
            {
                return Err(InitialProfileError::SavedRecovery);
            }
            if unchanged {
                fs::remove_file(&dirty).map_err(|_| InitialProfileError::SavedRecovery)?;
            }
        }
        Err(error) if unchanged && error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(InitialProfileError::SavedRecovery),
    }
    retire_pending_object(&committed, pending).map_err(|_| InitialProfileError::SavedRecovery)?;
    root.clear_profile_current_pending_sync(&committed)
        .map_err(|_| InitialProfileError::SavedRecovery)?;
    Ok(unchanged)
}

/// One existing Initial Generation SHA-256 container, signed R2 PUT and verified
/// Worker Commit owner. Both the legacy initial adapter and the new closed
/// local DRAFT use it; no second backup format, protocol or cloud writer.
#[cfg(test)]
fn seal_upload_commit_initial<T: MachineHttpPort, U: SignedGenerationObjectPutPort>(
    tenant: &TenantId,
    profile: &ProfileId,
    generation: &GenerationId,
    version: u64,
    plaintext: &[u8],
    transport: &mut T,
    uploader: &mut U,
) -> Result<(String, InitialGenerationCommitted), InitialProfileError> {
    let path = format!(
        "/bridge/v1/tenants/{}/profiles/{}/generation-initialization",
        tenant.as_str(),
        profile.as_str()
    );
    let generation_id = generation.as_str().to_owned();
    let expected_profile_version = version;
    #[cfg(windows)]
    let sealing_started = std::time::Instant::now();
    let digest = PlaintextDigest::calculate(plaintext).bytes();
    let material = write_admission_from_response(post(
        transport,
        &path,
        &Request::WriteAdmission {
            writer: fixture_initial_writer(),
            generation_id: generation_id.clone(),
            expected_profile_version,
            plaintext_digest: hex(&digest),
        },
    )?)
    .map_err(|_| InitialProfileError::ContainerWrite)?;
    let _admitted = material;
    // First generation has no base. Never fabricate a source generation or container digest.
    let metadata = GenerationMetadata::for_plaintext(
        GenerationIdentity::new(tenant.clone(), profile.clone(), generation.clone(), None),
        plaintext,
    )
    .map_err(|_| InitialProfileError::ContainerWrite)?;
    let sealed =
        seal_generation(&metadata, plaintext).map_err(|_| InitialProfileError::ContainerWrite)?;
    if PlaintextDigest::calculate(plaintext).bytes() != digest {
        return Err(InitialProfileError::Snapshot);
    }
    let metadata_digest = sealed
        .metadata_digest()
        .bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let container_digest = sealed
        .container_digest()
        .bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let container_bytes =
        u64::try_from(sealed.container().len()).map_err(|_| InitialProfileError::ContainerWrite)?;
    #[cfg(windows)]
    eprintln!(
        "bridge_initial_phase name=snapshot_and_seal elapsed_ms={}",
        sealing_started.elapsed().as_millis()
    );
    #[cfg(windows)]
    let upload_started = std::time::Instant::now();
    let upload = Request::UploadCapability {
        writer: fixture_initial_writer(),
        generation_id: generation_id.clone(),
        expected_profile_version,
        metadata_digest: metadata_digest.clone(),
        container_digest: container_digest.clone(),
        container_bytes,
    };
    let authorization: BridgeGenerationUploadCapabilityResponse =
        decode(post(transport, &path, &upload)?)?;
    if let GenerationUploadAuthorization::UploadRequired(capability) =
        decode_upload_authorization::<core::convert::Infallible>(authorization)
            .map_err(|_| InitialProfileError::Upload)?
    {
        uploader
            .put_exact(&capability, sealed.container())
            .map_err(|_| InitialProfileError::Upload)?;
    }
    // The authoritative Commit handler verifies the exact encrypted R2
    // descriptor again *before* persisting READY and issuing a claim.
    // A second UploadCapability call would repeat the same read, add
    // another network round trip and still not replace commit validation.
    // No browser can start unless Commit succeeds with that exact object.
    let receipt: InitialGenerationCommitted = decode(post(
        transport,
        &path,
        &Request::Commit {
            writer: fixture_initial_writer(),
            generation_id: generation_id.clone(),
            expected_profile_version,
            metadata_digest,
            container_digest: container_digest.clone(),
            container_bytes,
        },
    )?)
    .map_err(|_| InitialProfileError::Commit)?;
    if receipt.generation_id != generation_id
        || receipt.profile_version != expected_profile_version + 1
    {
        return Err(InitialProfileError::Commit);
    }
    #[cfg(windows)]
    eprintln!(
        "bridge_initial_phase name=upload_verify_commit elapsed_ms={}",
        upload_started.elapsed().as_millis()
    );
    Ok((container_digest, receipt))
}

#[cfg(test)]
fn fixture_initial_writer() -> InitialGenerationWriter {
    InitialGenerationWriter {
        session_id: "session_initial_test".to_owned(),
        epoch: 1,
        fencing_token: "fence_initial_test".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_readback_uses_authenticated_server_state_not_stale_uri()
    -> Result<(), Box<dyn std::error::Error>> {
        struct Reply(MachineHttpResponse);
        impl MachineHttpPort for Reply {
            type Error = ();
            fn request(
                &mut self,
                method: MachineHttpMethod,
                path: &str,
                _: &CorrelationId,
                body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, ()> {
                assert_eq!(method, MachineHttpMethod::Get);
                assert_eq!(
                    path,
                    "/bridge/v1/tenants/tenant_draft_test/profiles/profile_draft_test/open-readback"
                );
                assert!(body.is_none());
                Ok(self.0.clone())
            }
        }
        let intent = InitialProfileOpen::parse(
            "profilebridge://open/v2/tenant_draft_test/actor_draft_test/profile_draft_test/1/DRAFT",
        )?;
        let generation = GenerationId::parse("generation_open_current")?;
        let mut reply = BridgeProfileOpenReadback {
            profile_id: intent.profile_id.as_str().to_owned(),
            profile_version: 4,
            status: ProfileStatusDto::Ready,
            generation_id: Some(generation.as_str().to_owned()),
            device_authorized: false,
        };
        let observed = |reply: &BridgeProfileOpenReadback| {
            read_open_current(
                &intent,
                &mut Reply(MachineHttpResponse::new(
                    200,
                    serde_json::to_vec(reply).map_err(|_| InitialProfileError::Authorization)?,
                )),
            )
        };
        assert_eq!(
            observed(&reply)?,
            OpenCurrentAuthority::Ready {
                generation,
                version: 4,
                device_authorized: false,
            }
        );
        reply.status = ProfileStatusDto::Draft;
        assert!(observed(&reply).is_err());
        reply.generation_id = None;
        assert_eq!(
            observed(&reply)?,
            OpenCurrentAuthority::Draft { version: 4 }
        );
        reply.status = ProfileStatusDto::Deleted;
        assert!(observed(&reply).is_err());
        reply.status = ProfileStatusDto::Draft;
        reply.profile_id = "profile_foreign".to_owned();
        assert!(observed(&reply).is_err());
        Ok(())
    }

    #[test]
    fn closed_draft_sync_refuses_missing_or_false_dirty_evidence_before_network()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::shipping_control_plane::MachineHttpResponse;
        use crate::shipping_generation_save::SignedGenerationUploadCapability;
        use profile_platform_primitives::TenantScope;

        struct NoTransport;
        impl MachineHttpPort for NoTransport {
            type Error = ();
            fn request(
                &mut self,
                _: MachineHttpMethod,
                _: &str,
                _: &CorrelationId,
                _: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, ()> {
                Err(())
            }
        }
        struct NoUpload;
        impl SignedGenerationObjectPutPort for NoUpload {
            type Error = ();
            fn put_exact(
                &mut self,
                _: &SignedGenerationUploadCapability,
                _: &[u8],
            ) -> Result<(), ()> {
                Err(())
            }
        }
        impl SignedGenerationObjectStreamPutPort for NoUpload {
            fn put_verified_stream(
                &mut self,
                _: &crate::shipping_generation_save::SignedGenerationUploadCapability,
                _: &mut crate::generation_object_spool::VerifiedGenerationObjectFile,
            ) -> Result<(), Self::Error> {
                Err(())
            }
        }

        let intent = InitialProfileOpen::parse(
            "profilebridge://open/v2/tenant_draft_test/actor_draft_test/profile_draft_test/1/DRAFT",
        )?;
        let actor = ActorContext::new(
            TenantScope::new(intent.tenant_id.clone()),
            intent.actor_id.clone(),
            CorrelationId::parse("corr_draft_test")?,
        );
        let device = DeviceId::parse("device_draft_test")?;
        let path = std::env::temp_dir().join(format!(
            "bridge-sync-draft-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        let root = MaterializationRoot::open_or_create(&path)?;
        let local_id = GenerationId::parse("generation_draft_test")?;
        let workspace =
            root.create_profile_current(&intent.tenant_id, &intent.profile_id, &local_id, 1)?;
        let sync = |transport: &mut NoTransport, uploader: &mut NoUpload| {
            sync_closed_local_draft(
                &intent,
                &actor,
                &device,
                &root,
                &fixture_initial_writer(),
                transport,
                uploader,
                &mut |_| Ok(()),
            )
        };
        assert_eq!(
            sync(&mut NoTransport, &mut NoUpload),
            Err(InitialProfileError::Snapshot)
        );
        std::fs::write(workspace.path().join(".local-unsynced"), b"invalid-marker")?;
        assert_eq!(
            sync(&mut NoTransport, &mut NoUpload),
            Err(InitialProfileError::Snapshot)
        );
        std::fs::remove_dir_all(&path)?;
        Ok(())
    }

    #[test]
    fn closed_draft_sync_rejects_ready_or_foreign_actor_without_network()
    -> Result<(), Box<dyn std::error::Error>> {
        struct NoTransport;
        impl MachineHttpPort for NoTransport {
            type Error = ();
            fn request(
                &mut self,
                _: MachineHttpMethod,
                _: &str,
                _: &CorrelationId,
                _: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, ()> {
                Err(())
            }
        }
        struct NoUpload;
        impl SignedGenerationObjectPutPort for NoUpload {
            type Error = ();
            fn put_exact(
                &mut self,
                _: &crate::shipping_generation_save::SignedGenerationUploadCapability,
                _: &[u8],
            ) -> Result<(), ()> {
                Err(())
            }
        }
        impl SignedGenerationObjectStreamPutPort for NoUpload {
            fn put_verified_stream(
                &mut self,
                _: &crate::shipping_generation_save::SignedGenerationUploadCapability,
                _: &mut crate::generation_object_spool::VerifiedGenerationObjectFile,
            ) -> Result<(), Self::Error> {
                Err(())
            }
        }

        use profile_platform_primitives::TenantScope;
        let intent = InitialProfileOpen::parse(
            "profilebridge://open/v2/tenant_reject_test/actor_reject_test/profile_reject_test/1/READY",
        )?;
        let actor = ActorContext::new(
            TenantScope::new(intent.tenant_id.clone()),
            intent.actor_id.clone(),
            CorrelationId::parse("corr_reject_test")?,
        );
        let device = DeviceId::parse("device_reject_test")?;
        let path = std::env::temp_dir().join(format!(
            "bridge-sync-reject-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        let root = MaterializationRoot::open_or_create(&path)?;
        assert_eq!(
            sync_closed_local_draft(
                &intent,
                &actor,
                &device,
                &root,
                &fixture_initial_writer(),
                &mut NoTransport,
                &mut NoUpload,
                &mut |_| Ok(()),
            ),
            Err(InitialProfileError::Authorization)
        );
        std::fs::remove_dir_all(&path)?;
        Ok(())
    }

    #[test]
    fn closed_draft_sync_commits_verified_object_then_clears_only_exact_dirty_marker()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::shipping_control_plane::MachineHttpResponse;
        use crate::shipping_generation_save::SignedGenerationUploadCapability;
        use control_plane_contract::generation_admission_api::BridgeGenerationWriteAdmissionResponse;
        use control_plane_contract::profile_generation_api::BridgeGenerationUploadCapabilityResponse;
        use profile_platform_primitives::TenantScope;
        struct VerifiedTransport {
            operations: Vec<&'static str>,
            fail_commit: bool,
            commit_descriptors: Vec<(String, String, u64)>,
        }
        impl MachineHttpPort for VerifiedTransport {
            type Error = ();
            fn request(
                &mut self,
                _: MachineHttpMethod,
                _: &str,
                _: &CorrelationId,
                body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, ()> {
                let input: Request = serde_json::from_slice(body.ok_or(())?).map_err(|_| ())?;
                let reply = match input {
                    Request::Prepare {
                        generation_id,
                        expected_profile_version,
                    } => {
                        self.operations.push("prepare");
                        serde_json::json!({
                            "state": "initialize",
                            "generationId": generation_id,
                            "expectedProfileVersion": expected_profile_version,
                        })
                    }
                    Request::WriteAdmission { .. } => {
                        self.operations.push("seal");
                        serde_json::to_value(BridgeGenerationWriteAdmissionResponse::approved())
                            .map_err(|_| ())?
                    }
                    Request::UploadCapability { .. } => {
                        self.operations.push("verify-upload");
                        serde_json::to_value(BridgeGenerationUploadCapabilityResponse::verified())
                            .map_err(|_| ())?
                    }
                    Request::Commit {
                        generation_id,
                        expected_profile_version,
                        metadata_digest,
                        container_digest,
                        container_bytes,
                        ..
                    } => {
                        self.operations.push("commit");
                        self.commit_descriptors.push((
                            metadata_digest,
                            container_digest,
                            container_bytes,
                        ));
                        if std::mem::take(&mut self.fail_commit) {
                            return Ok(MachineHttpResponse::new(503, Vec::new()));
                        }
                        serde_json::json!({
                            "generationId": generation_id,
                            "profileVersion": expected_profile_version + 1,
                            "replayed": false,
                        })
                    }
                };
                Ok(MachineHttpResponse::new(
                    200,
                    serde_json::to_vec(&reply).map_err(|_| ())?,
                ))
            }
        }
        struct NoUpload;
        impl SignedGenerationObjectPutPort for NoUpload {
            type Error = ();
            fn put_exact(
                &mut self,
                _: &SignedGenerationUploadCapability,
                _: &[u8],
            ) -> Result<(), ()> {
                Err(())
            }
        }
        impl SignedGenerationObjectStreamPutPort for NoUpload {
            fn put_verified_stream(
                &mut self,
                _: &crate::shipping_generation_save::SignedGenerationUploadCapability,
                _: &mut crate::generation_object_spool::VerifiedGenerationObjectFile,
            ) -> Result<(), Self::Error> {
                Err(())
            }
        }

        for fail_commit in [false, true] {
            let intent = InitialProfileOpen::parse(
                "profilebridge://open/v2/tenant_draft_sync/actor_draft_sync/profile_draft_sync/1/DRAFT",
            )?;
            let actor = ActorContext::new(
                TenantScope::new(intent.tenant_id.clone()),
                intent.actor_id.clone(),
                CorrelationId::parse("corr_draft_sync")?,
            );
            let device = DeviceId::parse("device_draft_sync")?;
            let path = std::env::temp_dir().join(format!(
                "bridge-sync-success-{}-{}",
                std::process::id(),
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
            ));
            let root = MaterializationRoot::open_or_create(&path)?;
            let local_id = GenerationId::parse("generation_local_draft_sync")?;
            let workspace =
                root.create_profile_current(&intent.tenant_id, &intent.profile_id, &local_id, 1)?;
            std::fs::create_dir(workspace.path().join("user_data"))?;
            std::fs::write(
                workspace.path().join("user_data/cookies.sqlite"),
                b"persistent-cookie-data",
            )?;
            std::fs::write(workspace.path().join("camoufox-config.json"), b"{}")?;
            std::fs::write(
                workspace.path().join(".local-unsynced"),
                b"local-unsynced-v2",
            )?;
            let mut transport = VerifiedTransport {
                operations: Vec::new(),
                fail_commit,
                commit_descriptors: Vec::new(),
            };
            let mut boundaries = Vec::new();
            let first = sync_closed_local_draft(
                &intent,
                &actor,
                &device,
                &root,
                &fixture_initial_writer(),
                &mut transport,
                &mut NoUpload,
                &mut |boundary| {
                    boundaries.push(boundary);
                    Ok(())
                },
            );
            assert_eq!(
                boundaries,
                [
                    ClosedSnapshotBoundary::Sealed,
                    ClosedSnapshotBoundary::PublicationFinished,
                ]
            );
            assert_eq!(
                transport.operations,
                ["prepare", "seal", "verify-upload", "commit"]
            );
            let spool = workspace
                .path()
                .parent()
                .ok_or("profile workspace has no parent")?
                .join(".profile-platform.pending-object.bpgc");
            if fail_commit {
                assert!(matches!(first, Err(InitialProfileError::Commit)));
                let pending = root.open_profile_current(&intent.tenant_id, &intent.profile_id)?;
                assert!(pending.pending_sync().is_some());
                assert!(spool.is_file());
                std::fs::write(
                    pending.path().join("user_data/cookies.sqlite"),
                    b"new user edits",
                )?;
                // A new materialization owner must reopen the same immutable object.
                let restarted = MaterializationRoot::open_or_create(&path)?;
                transport.operations.clear();
                boundaries.clear();
                let recovered = sync_closed_local_draft(
                    &intent,
                    &actor,
                    &device,
                    &restarted,
                    &fixture_initial_writer(),
                    &mut transport,
                    &mut NoUpload,
                    &mut |boundary| {
                        boundaries.push(boundary);
                        Ok(())
                    },
                )?;
                assert_eq!(recovered, ClosedSaveProgress::NewerLocalEdits);
                assert_eq!(transport.operations, ["verify-upload", "commit"]);
                assert_eq!(transport.commit_descriptors.len(), 2);
                assert_eq!(
                    transport.commit_descriptors[0],
                    transport.commit_descriptors[1]
                );
                assert_eq!(
                    boundaries,
                    [
                        ClosedSnapshotBoundary::Sealed,
                        ClosedSnapshotBoundary::PublicationFinished,
                    ]
                );
            } else {
                assert_eq!(first?, ClosedSaveProgress::CurrentConfirmed);
            }
            let confirmed = root.open_profile_current(&intent.tenant_id, &intent.profile_id)?;
            assert_eq!(confirmed.path(), workspace.path());
            assert_eq!(confirmed.base_generation_id(), Some(&local_id));
            assert_eq!(confirmed.profile_version(), 2);
            assert!(confirmed.pending_sync().is_none());
            assert_eq!(
                confirmed.path().join(".local-unsynced").exists(),
                fail_commit
            );
            assert!(!spool.exists());
            assert_eq!(
                std::fs::read(confirmed.path().join("user_data/cookies.sqlite"))?,
                if fail_commit {
                    b"new user edits".as_slice()
                } else {
                    b"persistent-cookie-data".as_slice()
                },
            );
            std::fs::remove_dir_all(path)?;
        }
        Ok(())
    }

    #[test]
    fn pending_draft_commit_reconciles_after_restart_without_replacing_local_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let path = std::env::temp_dir().join(format!(
            "bridge-pending-draft-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        let root = MaterializationRoot::open_or_create(&path)?;
        let tenant = TenantId::parse("tenant_pending_draft")?;
        let profile = ProfileId::parse("profile_pending_draft")?;
        let local = GenerationId::parse("generation_pending_draft")?;
        let device = DeviceId::parse("device_pending_draft")?;
        let draft = root.create_profile_current(&tenant, &profile, &local, 1)?;
        std::fs::create_dir_all(draft.path().join("user_data"))?;
        std::fs::write(
            draft.path().join("user_data/cookies.sqlite"),
            b"original snapshot",
        )?;
        std::fs::write(draft.path().join(".local-unsynced"), b"local-unsynced-v2")?;
        let inventory = draft.inventory()?;
        let (plaintext_bytes, plaintext_digest) =
            digest_closed_workspace_streaming(&draft, &inventory)?;
        let pending = PendingSyncDescriptor::new(
            local.clone(),
            [0x11; 32],
            [0x22; 32],
            4_096,
            plaintext_digest,
            plaintext_bytes,
        )?;
        let prepared = root.set_profile_current_pending_sync(&draft, pending)?;
        let committed = root.mark_profile_current_pending_sync_committed(&prepared)?;
        let committed_pending = committed
            .pending_sync()
            .cloned()
            .ok_or("committed checkpoint missing")?;
        let writer = BridgeWorkspaceLock::acquire(&committed, &device, 1)?;
        assert!(finish_pending_sync_under_writer(
            &root,
            &committed,
            &committed_pending
        )?);
        writer.release()?;

        let recovered = root.open_profile_current(&tenant, &profile)?;
        assert_eq!(recovered.generation_id(), &local);
        assert_eq!(recovered.base_generation_id(), Some(&local));
        assert_eq!(recovered.profile_version(), 2);
        assert!(recovered.pending_sync().is_none());
        assert!(!recovered.path().join(".local-unsynced").exists());
        assert_eq!(
            std::fs::read(recovered.path().join("user_data/cookies.sqlite"))?,
            b"original snapshot"
        );
        std::fs::remove_dir_all(path)?;
        Ok(())
    }

    #[test]
    fn pending_ready_commit_advances_base_but_preserves_edits_made_after_snapshot()
    -> Result<(), Box<dyn std::error::Error>> {
        let path = std::env::temp_dir().join(format!(
            "bridge-pending-ready-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        let root = MaterializationRoot::open_or_create(&path)?;
        let tenant = TenantId::parse("tenant_pending_ready")?;
        let profile = ProfileId::parse("profile_pending_ready")?;
        let base = GenerationId::parse("generation_pending_ready_base")?;
        let candidate = GenerationId::parse("generation_pending_ready_next")?;
        let device = DeviceId::parse("device_pending_ready")?;
        let draft = root.create_profile_current(&tenant, &profile, &base, 1)?;
        std::fs::create_dir_all(draft.path().join("user_data"))?;
        std::fs::write(
            draft.path().join("user_data/cookies.sqlite"),
            b"original snapshot",
        )?;
        let ready = root.update_profile_current_sync_base(&draft, &base, 2)?;
        std::fs::write(ready.path().join(".local-unsynced"), b"local-unsynced-v2")?;
        let inventory = ready.inventory()?;
        let (plaintext_bytes, plaintext_digest) =
            digest_closed_workspace_streaming(&ready, &inventory)?;
        let pending = PendingSyncDescriptor::new(
            candidate.clone(),
            [0x31; 32],
            [0x42; 32],
            8_192,
            plaintext_digest,
            plaintext_bytes,
        )?;
        let prepared = root.set_profile_current_pending_sync(&ready, pending)?;
        std::fs::write(
            prepared.path().join("user_data/cookies.sqlite"),
            b"new user edits",
        )?;
        let writer = BridgeWorkspaceLock::acquire(&prepared, &device, 2)?;
        assert!(!finish_pending_sync_under_writer(
            &root,
            &prepared,
            prepared
                .pending_sync()
                .ok_or("pending checkpoint missing")?,
        )?);
        writer.release()?;

        let recovered = root.open_profile_current(&tenant, &profile)?;
        assert_eq!(recovered.generation_id(), &candidate);
        assert_eq!(recovered.base_generation_id(), Some(&candidate));
        assert_eq!(recovered.profile_version(), 3);
        assert!(recovered.pending_sync().is_none());
        assert_eq!(
            std::fs::read(recovered.path().join("user_data/cookies.sqlite"))?,
            b"new user edits"
        );
        assert_eq!(
            std::fs::read(recovered.path().join(".local-unsynced"))?,
            b"local-unsynced-v2"
        );
        // The next closed snapshot must become the next CURRENT, not be
        // skipped because the preceding upload was already confirmed.
        let last = GenerationId::parse("generation_pending_ready_last")?;
        let (bytes, digest) =
            digest_closed_workspace_streaming(&recovered, &recovered.inventory()?)?;
        let next =
            PendingSyncDescriptor::new(last.clone(), [0x53; 32], [0x64; 32], 8192, digest, bytes)?;
        let prepared = root.set_profile_current_pending_sync(&recovered, next)?;
        let writer = BridgeWorkspaceLock::acquire(&prepared, &device, 3)?;
        assert!(finish_pending_sync_under_writer(
            &root,
            &prepared,
            prepared
                .pending_sync()
                .ok_or("last pending checkpoint missing")?,
        )?);
        writer.release()?;
        let confirmed = root.open_profile_current(&tenant, &profile)?;
        assert_eq!(confirmed.base_generation_id(), Some(&last));
        assert_eq!(confirmed.profile_version(), 4);
        assert!(confirmed.pending_sync().is_none());
        assert!(!confirmed.path().join(".local-unsynced").exists());
        assert_eq!(
            std::fs::read(confirmed.path().join("user_data/cookies.sqlite"))?,
            b"new user edits"
        );
        std::fs::remove_dir_all(path)?;
        Ok(())
    }

    #[test]
    fn existing_profile_goes_directly_to_claim_without_materialization_or_upload()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::runtime_bundle::ApprovedRuntimeBundle;
        use crate::shipping_control_plane::MachineHttpResponse;
        use crate::shipping_generation_save::SignedGenerationUploadCapability;
        use profile_platform_primitives::{ActorId, TenantScope};
        struct Transport;
        impl MachineHttpPort for Transport {
            type Error = ();
            fn request(
                &mut self,
                _: MachineHttpMethod,
                _: &str,
                _: &CorrelationId,
                body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, ()> {
                assert!(matches!(
                    serde_json::from_slice::<Request>(body.ok_or(())?).map_err(|_| ())?,
                    Request::Prepare { .. }
                ));
                Ok(MachineHttpResponse::new(200, br#"{"state":"launch","launch":{"launchUri":"profilebridge://claim/claim_ready_0123456789abcdef0123456789","expiresAtMs":1000}}"#.to_vec()))
            }
        }
        struct NoBundle;
        impl RuntimeBundleSelectionPort for NoBundle {
            type Error = ();
            fn select_bundle(&mut self) -> Result<ApprovedRuntimeBundle, ()> {
                Err(())
            }
        }
        struct NoUpload;
        impl SignedGenerationObjectPutPort for NoUpload {
            type Error = ();
            fn put_exact(
                &mut self,
                _: &SignedGenerationUploadCapability,
                _: &[u8],
            ) -> Result<(), ()> {
                Err(())
            }
        }
        impl SignedGenerationObjectStreamPutPort for NoUpload {
            fn put_verified_stream(
                &mut self,
                _: &crate::shipping_generation_save::SignedGenerationUploadCapability,
                _: &mut crate::generation_object_spool::VerifiedGenerationObjectFile,
            ) -> Result<(), Self::Error> {
                Err(())
            }
        }

        let intent = InitialProfileOpen::parse(
            "profilebridge://open/v2/tenant_123/actor_123/profile_123/1/DRAFT",
        )?;
        let actor = ActorContext::new(
            TenantScope::new(intent.tenant_id.clone()),
            ActorId::parse("actor_123")?,
            CorrelationId::parse("corr_existing")?,
        );
        let device = DeviceId::parse("device_123")?;
        let path = std::env::temp_dir().join(format!(
            "bridge-existing-initial-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        let root = MaterializationRoot::open_or_create(&path)?;
        let result = initialize(
            &intent,
            &actor,
            &device,
            &root,
            |_, _| Err(InitialProfileError::Runtime),
            &mut NoBundle,
            &mut Transport,
            &mut NoUpload,
        );
        assert!(result.is_ok());
        assert!(!path.join(intent.tenant_id.as_str()).exists());
        std::fs::remove_dir_all(&path)?;
        Ok(())
    }
    #[test]
    fn committed_initial_generation_retains_local_bytes_after_binding_failure_and_replays_launch()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::runtime_bundle::ApprovedRuntimeBundle;
        use crate::shipping_control_plane::MachineHttpResponse;
        use crate::shipping_generation_save::SignedGenerationUploadCapability;
        use crate::test_support::browser_identity_fixture;
        use control_plane_contract::generation_admission_api::BridgeGenerationWriteAdmissionResponse;
        use control_plane_contract::profile_generation_api::BridgeGenerationUploadCapabilityResponse;
        use profile_platform_primitives::{ActorId, TenantScope};
        use runtime_bundle_domain::{
            BundleRelativePath, InventoryEntry, RuntimeInventory, RuntimeManifest, RuntimePlatform,
            Sha256Digest,
        };
        use std::fs;
        use std::path::PathBuf;

        fn bundle() -> Result<ApprovedRuntimeBundle, Box<dyn std::error::Error>> {
            let a = Sha256Digest::parse("a".repeat(64))?;
            let b = Sha256Digest::parse("b".repeat(64))?;
            let entry = BundleRelativePath::parse("camouhost/main.py")?;
            Ok(ApprovedRuntimeBundle::validate(
                RuntimeManifest::new(
                    "0.1.0",
                    "3.12",
                    RuntimePlatform::WindowsX86_64,
                    entry.clone(),
                    a.clone(),
                )?,
                RuntimeInventory::new([InventoryEntry::new(entry, 10, b)])?,
                &a,
            )?)
        }

        struct Bundle(ApprovedRuntimeBundle);
        impl RuntimeBundleSelectionPort for Bundle {
            type Error = ();
            fn select_bundle(&mut self) -> Result<ApprovedRuntimeBundle, ()> {
                Ok(self.0.clone())
            }
        }

        struct NoUpload;
        impl SignedGenerationObjectPutPort for NoUpload {
            type Error = ();
            fn put_exact(
                &mut self,
                _: &SignedGenerationUploadCapability,
                _: &[u8],
            ) -> Result<(), ()> {
                Err(())
            }
        }
        impl SignedGenerationObjectStreamPutPort for NoUpload {
            fn put_verified_stream(
                &mut self,
                _: &crate::shipping_generation_save::SignedGenerationUploadCapability,
                _: &mut crate::generation_object_spool::VerifiedGenerationObjectFile,
            ) -> Result<(), Self::Error> {
                Err(())
            }
        }

        #[derive(Default)]
        struct CommittingTransport {
            committed_generation: Option<String>,
            commit_count: u64,
            upload_capability_count: u64,
        }
        impl MachineHttpPort for CommittingTransport {
            type Error = ();
            fn request(
                &mut self,
                _: MachineHttpMethod,
                _: &str,
                _: &CorrelationId,
                body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, ()> {
                let request: Request = serde_json::from_slice(body.ok_or(())?).map_err(|_| ())?;
                let value = match request {
                    Request::Prepare {
                        generation_id,
                        expected_profile_version,
                    } => {
                        self.committed_generation = Some(generation_id.clone());
                        serde_json::json!({
                            "state": "initialize",
                            "generationId": generation_id,
                            "expectedProfileVersion": expected_profile_version,
                        })
                    }
                    Request::WriteAdmission { .. } => {
                        serde_json::to_value(BridgeGenerationWriteAdmissionResponse::approved())
                            .map_err(|_| ())?
                    }
                    Request::UploadCapability { .. } => {
                        self.upload_capability_count += 1;
                        serde_json::to_value(BridgeGenerationUploadCapabilityResponse::verified())
                            .map_err(|_| ())?
                    }
                    Request::Commit {
                        generation_id,
                        expected_profile_version,
                        ..
                    } => {
                        self.commit_count += 1;
                        serde_json::json!({
                            "generationId": generation_id,
                            "profileVersion": expected_profile_version + 1,
                            "replayed": false,
                        })
                    }
                };
                Ok(MachineHttpResponse::new(
                    200,
                    serde_json::to_vec(&value).map_err(|_| ())?,
                ))
            }
        }

        struct ReplayTransport;
        impl MachineHttpPort for ReplayTransport {
            type Error = ();
            fn request(
                &mut self,
                _: MachineHttpMethod,
                _: &str,
                _: &CorrelationId,
                body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, ()> {
                if !matches!(
                    serde_json::from_slice::<Request>(body.ok_or(())?).map_err(|_| ())?,
                    Request::Prepare { .. },
                ) {
                    return Err(());
                }
                Ok(MachineHttpResponse::new(
                    200,
                    br#"{"state":"launch","launch":{"launchUri":"profilebridge://claim/claim_ready_0123456789abcdef0123456789","expiresAtMs":1000}}"#.to_vec(),
                ))
            }
        }

        let intent = InitialProfileOpen::parse(
            "profilebridge://open/v2/tenant_initial_retain/actor_initial_retain/profile_initial_retain/1/DRAFT",
        )?;
        let actor = ActorContext::new(
            TenantScope::new(intent.tenant_id.clone()),
            ActorId::parse("actor_initial_retain")?,
            CorrelationId::parse("corr_initial_retain")?,
        );
        let device = DeviceId::parse("device_initial_retain")?;
        let root_path: PathBuf = std::env::temp_dir().join(format!(
            "bridge-initial-commit-preservation-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
        ));
        let root = MaterializationRoot::open_or_create(&root_path)?;
        let mut bundle_owner = Bundle(bundle()?);
        let mut transport = CommittingTransport::default();
        let result = initialize(
            &intent,
            &actor,
            &device,
            &root,
            |workspace, _bundle| {
                let config = b"{\"postCommitFixture\":true}";
                fs::write(workspace.path().join("camoufox-config.json"), config)
                    .map_err(|_| InitialProfileError::Snapshot)?;
                // Simulate host-local sidecar write conflict after the server commit.
                let sidecar = workspace
                    .path()
                    .parent()
                    .ok_or(InitialProfileError::Snapshot)?
                    .join(format!(
                        ".{}.materialization",
                        workspace.generation_id().as_str()
                    ));
                fs::write(sidecar, b"existing-uncertain-local-evidence")
                    .map_err(|_| InitialProfileError::Snapshot)?;
                let sha: [u8; 32] = Sha256::digest(config).into();
                browser_identity_fixture(
                    "2.0.0",
                    "a".repeat(64),
                    &format!("profile-stability-v1-probe-{}", "b".repeat(64)),
                    hex(&sha),
                )
                .map_err(|_| InitialProfileError::Snapshot)
            },
            &mut bundle_owner,
            &mut transport,
            &mut NoUpload,
        );
        assert_eq!(result, Err(InitialProfileError::SavedRecovery));
        assert_eq!(transport.commit_count, 1);
        assert_eq!(
            transport.upload_capability_count, 1,
            "Commit is the sole final R2 verification; no redundant capability retry"
        );
        let generation = GenerationId::parse(
            transport
                .committed_generation
                .ok_or("missing committed generation")?,
        )?;
        let workspace = root.open_generation(&intent.tenant_id, &intent.profile_id, &generation)?;
        assert_eq!(
            fs::read(workspace.path().join("camoufox-config.json"))?,
            b"{\"postCommitFixture\":true}"
        );
        assert_eq!(
            fs::read(
                workspace
                    .path()
                    .parent()
                    .ok_or("no parent")?
                    .join(format!(".{}.materialization", generation.as_str()))
            )?,
            b"existing-uncertain-local-evidence",
        );

        // A second app request resolves the server's already committed launch; no bundle,
        // new local initial generation or second cloud commit is ever prepared.
        struct NoBundle;
        impl RuntimeBundleSelectionPort for NoBundle {
            type Error = ();
            fn select_bundle(&mut self) -> Result<ApprovedRuntimeBundle, ()> {
                Err(())
            }
        }
        let replay = initialize(
            &intent,
            &actor,
            &device,
            &root,
            |_, _| Err(InitialProfileError::Runtime),
            &mut NoBundle,
            &mut ReplayTransport,
            &mut NoUpload,
        )
        .map_err(|_| std::io::Error::other("replayed committed launch was rejected"))?;
        assert_eq!(
            replay,
            Some(ClaimUri::parse(
                "profilebridge://claim/claim_ready_0123456789abcdef0123456789"
            )?),
        );
        assert!(workspace.path().exists());
        fs::remove_dir_all(&root_path)?;
        Ok(())
    }

    #[test]
    fn ready_reauthorization_requests_one_new_server_claim_and_never_initializes()
    -> Result<(), Box<dyn std::error::Error>> {
        use profile_platform_primitives::TenantScope;
        struct Reply {
            ready: bool,
            calls: usize,
        }
        impl MachineHttpPort for Reply {
            type Error = ();
            fn request(
                &mut self,
                method: MachineHttpMethod,
                path: &str,
                _: &CorrelationId,
                body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, ()> {
                assert_eq!(method, MachineHttpMethod::PostJson);
                assert!(path.ends_with("/generation-initialization"));
                assert!(matches!(
                    serde_json::from_slice::<Request>(body.ok_or(())?).map_err(|_| ())?,
                    Request::Prepare { .. }
                ));
                self.calls += 1;
                let body = if self.ready {
                    br#"{"state":"launch","launch":{"launchUri":"profilebridge://claim/claim_fresh_0123456789abcdef0123456789","expiresAtMs":1000}}"#.to_vec()
                } else {
                    serde_json::to_vec(&InitialGenerationPrepared::Initialize {
                        generation_id: "generation_draft_not_allowed".to_owned(),
                        expected_profile_version: 1,
                    })
                    .map_err(|_| ())?
                };
                Ok(MachineHttpResponse::new(200, body))
            }
        }
        let intent = InitialProfileOpen::parse(
            "profilebridge://open/v2/tenant_123/actor_123/profile_123/1/READY",
        )?;
        let actor = ActorContext::new(
            TenantScope::new(intent.tenant_id.clone()),
            ActorId::parse("actor_123")?,
            CorrelationId::parse("corr_new_ready_launch")?,
        );
        let device = DeviceId::parse("device_123")?;
        let mut ready = Reply {
            ready: true,
            calls: 0,
        };
        assert_eq!(
            reauthorize_current_ready_generation(&intent, &actor, &device, &mut ready)
                .map_err(|_| std::io::Error::other("fresh ready launch authorization failed"))?,
            ClaimUri::parse("profilebridge://claim/claim_fresh_0123456789abcdef0123456789")?
        );
        assert_eq!(ready.calls, 1);
        let mut draft = Reply {
            ready: false,
            calls: 0,
        };
        assert_eq!(
            reauthorize_current_ready_generation(&intent, &actor, &device, &mut draft),
            Err(InitialProfileError::Authorization)
        );
        assert_eq!(draft.calls, 1);
        Ok(())
    }

    #[test]
    fn ready_reauthorization_keeps_verified_terminal_conflicts_typed()
    -> Result<(), Box<dyn std::error::Error>> {
        use profile_platform_primitives::TenantScope;

        struct Refusal {
            correlated: bool,
            code: &'static str,
            status: u16,
        }
        impl MachineHttpPort for Refusal {
            type Error = ();
            fn request(
                &mut self,
                method: MachineHttpMethod,
                path: &str,
                correlation_id: &CorrelationId,
                body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, ()> {
                assert_eq!(method, MachineHttpMethod::PostJson);
                assert!(path.ends_with("/generation-initialization"));
                assert!(body.is_some());
                let payload = control_plane_contract::public_api::ProblemPayload {
                    problem_type: control_plane_contract::public_api::problem_type_for_code(
                        self.code,
                    )
                    .to_owned(),
                    title: "Request Refused".to_owned(),
                    status: self.status,
                    code: self.code.to_owned(),
                    correlation_id: if self.correlated {
                        correlation_id.as_str().to_owned()
                    } else {
                        "corr_foreign_request".to_owned()
                    },
                };
                Ok(MachineHttpResponse::new(
                    self.status,
                    serde_json::to_vec(&payload).map_err(|_| ())?,
                ))
            }
        }

        let intent = InitialProfileOpen::parse(
            "profilebridge://open/v2/tenant_123/actor_123/profile_123/1/READY",
        )?;
        let actor = ActorContext::new(
            TenantScope::new(intent.tenant_id.clone()),
            ActorId::parse("actor_123")?,
            CorrelationId::parse("corr_retry_conflict")?,
        );
        let device = DeviceId::parse("device_123")?;
        assert_eq!(
            reauthorize_current_ready_generation(
                &intent,
                &actor,
                &device,
                &mut Refusal {
                    correlated: true,
                    code: "lease_conflict",
                    status: 409,
                }
            ),
            Err(InitialProfileError::LeaseConflict)
        );
        for code in ["version_conflict", "invalid_state", "replay_rejected"] {
            assert_eq!(
                reauthorize_current_ready_generation(
                    &intent,
                    &actor,
                    &device,
                    &mut Refusal {
                        correlated: true,
                        code,
                        status: 409,
                    }
                ),
                Err(InitialProfileError::ServerRejected),
                "a verified {code} must stop instead of repeating an identical Prepare"
            );
        }
        for (correlated, code) in [
            (false, "lease_conflict"),
            (false, "version_conflict"),
            (true, "conflict"),
        ] {
            assert_eq!(
                reauthorize_current_ready_generation(
                    &intent,
                    &actor,
                    &device,
                    &mut Refusal {
                        correlated,
                        code,
                        status: 409,
                    }
                ),
                Err(InitialProfileError::Authorization),
                "unverified or ambiguous 409 cannot fabricate a terminal verdict"
            );
        }
        for status in [408, 429, 500, 503] {
            assert_eq!(
                reauthorize_current_ready_generation(
                    &intent,
                    &actor,
                    &device,
                    &mut Refusal {
                        correlated: true,
                        code: "dependency_unavailable",
                        status,
                    }
                ),
                Err(InitialProfileError::Authorization),
                "uncertain HTTP {status} must retain the ordinary recovery path"
            );
        }
        Ok(())
    }

    #[test]
    fn first_open_uri_has_typed_locators_version_and_authoritative_status() {
        assert!(
            InitialProfileOpen::parse(
                "profilebridge://open/v2/tenant_123/actor_123/profile_123/1/DRAFT"
            )
            .is_ok()
        );
        assert!(
            InitialProfileOpen::parse(
                "profilebridge://open/v2/tenant_123/actor_123/profile_123/1/READY"
            )
            .is_ok()
        );
        for suffix in [
            "0/DRAFT",
            "01/DRAFT",
            "-1/DRAFT",
            "1?origin=https://evil.invalid/DRAFT",
            "1/extra/DRAFT",
            "9223372036854775807/DRAFT",
            "1/UNKNOWN",
            "1/draft",
            "1/DRAFT/extra",
        ] {
            assert!(
                InitialProfileOpen::parse(&format!(
                    "profilebridge://open/v2/tenant_123/actor_123/profile_123/{suffix}"
                ))
                .is_err()
            );
        }
        assert!(
            InitialProfileOpen::parse("profilebridge://open/v1/tenant_123/actor_123/profile_123/1")
                .is_err()
        );
    }
    #[test]
    fn closed_draft_sync_recovers_interrupted_bridge_marker_before_existing_sync()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::shipping_control_plane::MachineHttpResponse;
        use crate::shipping_generation_save::{
            SignedGenerationObjectPutPort, SignedGenerationUploadCapability,
        };
        use profile_platform_primitives::TenantScope;

        struct FailingTransport {
            calls: usize,
        }
        impl MachineHttpPort for FailingTransport {
            type Error = ();
            fn request(
                &mut self,
                _: MachineHttpMethod,
                _: &str,
                _: &CorrelationId,
                _: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, ()> {
                self.calls += 1;
                Err(())
            }
        }
        struct NoUpload;
        impl SignedGenerationObjectPutPort for NoUpload {
            type Error = ();
            fn put_exact(
                &mut self,
                _: &SignedGenerationUploadCapability,
                _: &[u8],
            ) -> Result<(), ()> {
                Err(())
            }
        }
        impl SignedGenerationObjectStreamPutPort for NoUpload {
            fn put_verified_stream(
                &mut self,
                _: &SignedGenerationUploadCapability,
                _: &mut crate::generation_object_spool::VerifiedGenerationObjectFile,
            ) -> Result<(), Self::Error> {
                Err(())
            }
        }

        let intent = InitialProfileOpen::parse(
            "profilebridge://open/v2/tenant_sync_recover/actor_sync_recover/profile_sync_recover/1/DRAFT",
        )?;
        let actor = ActorContext::new(
            TenantScope::new(intent.tenant_id.clone()),
            intent.actor_id.clone(),
            CorrelationId::parse("corr_sync_recover")?,
        );
        let device = DeviceId::parse("device_sync_recover")?;
        let path = std::env::temp_dir().join(format!(
            "bridge-sync-recover-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        let root = MaterializationRoot::open_or_create(&path)?;
        let generation = GenerationId::parse("generation_sync_recover")?;
        let workspace =
            root.create_profile_current(&intent.tenant_id, &intent.profile_id, &generation, 1)?;
        std::fs::create_dir(workspace.path().join("user_data"))?;
        std::fs::write(
            workspace.path().join("user_data/cookies.sqlite"),
            b"native-browser-state",
        )?;
        let dirty = workspace.path().join(".local-unsynced");
        std::fs::write(&dirty, b"local-unsynced-v2")?;

        let interrupted = BridgeWorkspaceLock::acquire(&workspace, &device, 1)?;
        drop(interrupted); // Native process died after creating the durable Bridge marker.

        let mut transport = FailingTransport { calls: 0 };
        let result = sync_closed_local_draft(
            &intent,
            &actor,
            &device,
            &root,
            &fixture_initial_writer(),
            &mut transport,
            &mut NoUpload,
            &mut |_| Ok(()),
        );
        assert!(result.is_err()); // The fake Worker transport deliberately refuses Prepare.
        assert_eq!(
            transport.calls, 1,
            "Sync must pass local lock admission before Worker I/O"
        );
        assert!(
            !workspace.path().join(".profile-platform.lock").exists(),
            "the recovered Bridge marker must be released after the closed snapshot"
        );
        assert_eq!(std::fs::read(&dirty)?, b"local-unsynced-v2");

        std::fs::remove_dir_all(&path)?;
        Ok(())
    }
}
