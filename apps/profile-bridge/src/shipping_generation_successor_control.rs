#[cfg(any(windows, test))]
use crate::browser_execution::{browser_writer_locks_absent, persist_committed_successor_binding};
#[cfg(any(test, feature = "synthetic-test-bin"))]
use crate::dirty_generation::GenerationWriteAdmission;
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
use crate::dirty_generation::GenerationWriteAdmissionPort;
#[cfg(any(test, feature = "synthetic-test-bin"))]
use crate::dirty_generation::PreparedDirtyGeneration;
#[cfg(any(windows, test))]
use crate::dirty_generation::recover_local_unsynced_native_clone;
#[cfg(any(windows, test))]
use crate::generation_reopen::GenerationDownloadCapability;
#[cfg(any(windows, test))]
use crate::generation_snapshot::{GenerationSnapshotError, WorkspaceSnapshotReader};
#[cfg(any(windows, test))]
use crate::local_profile::{
    BridgeWorkspaceLock, LocalGenerationRecord, LocalProfileError, MaterializationRoot,
};
#[cfg(windows)]
use crate::shipping_control_plane::SharedControlPlaneCoordinator;
use crate::shipping_control_plane::ShippingControlPlaneError;
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
use crate::shipping_control_plane::{
    MachineHttpMethod, MachineHttpPort, MachineHttpResponse, safe_machine_problem_code,
};
#[cfg(any(windows, test))]
use crate::shipping_generation_save::CommittedGenerationSuccessor;
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
use crate::shipping_generation_save::GenerationSuccessorCommitOutcome;
#[cfg(any(test, feature = "synthetic-test-bin"))]
use crate::shipping_generation_save::GenerationSuccessorControlPort;
#[cfg(any(windows, test))]
use crate::shipping_generation_save::SignedGenerationObjectStreamPutPort;
use crate::shipping_generation_save::{
    GenerationUploadAuthorization, SignedGenerationUploadCapability,
};
#[cfg(any(windows, test))]
use crate::shipping_save_attempt::{ReadOnlySaveAttempt, discover_unresolved_exact_save_attempt};
#[cfg(any(windows, test))]
use crate::shipping_save_attempt::{
    ReadOnlyStreamedSaveAttempt, discover_unresolved_streaming_exact_save_attempt,
};
#[cfg(any(windows, test))]
use crate::shipping_save_attempt::{
    SaveAttemptEvidenceError, ScopedPendingSaveEvidence, classify_scoped_pending_save_evidence,
    deterministic_lone_unsynced_successor, local_unsynced_matches_fresh_lease,
    native_rescue_interrupted_under_fresh_lease,
    persist_streaming_exact_save_attempt_from_lone_intent,
    retire_active_exact_attempt_after_restart, retire_active_streamed_attempt_after_restart,
    retire_matching_local_unsynced_after_restart,
    retire_matching_streamed_local_unsynced_after_restart,
};
use control_plane_contract::profile_generation_api::BridgeGenerationUploadCapabilityResponse;
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
use control_plane_contract::profile_generation_api::{
    BRIDGE_PROFILE_GENERATION_COMMIT_PATH_TEMPLATE,
    BRIDGE_PROFILE_GENERATION_UPLOAD_CAPABILITY_PATH_TEMPLATE,
    BridgeGenerationSuccessorCommitOutcomeDto, BridgeGenerationSuccessorCommitResponse,
    BridgeProfileGenerationSuccessorRequest,
};
#[cfg(any(windows, test))]
use control_plane_contract::profile_generation_api::{
    BRIDGE_PROFILE_GENERATION_LOCAL_UNSYNCED_RETRY_DECISION_PATH_TEMPLATE,
    BRIDGE_PROFILE_GENERATION_RETRY_DECISION_PATH_TEMPLATE,
    BridgeGenerationLocalUnsyncedRetryDecisionRequest,
    BridgeGenerationSuccessorRetryDecisionRequest, BridgeGenerationSuccessorRetryDecisionResponse,
    BridgeGenerationSuccessorRetryVerdict,
};
#[cfg(any(windows, test))]
use control_plane_contract::profile_generation_api::{
    BRIDGE_PROFILE_GENERATION_OBSERVE_PATH_TEMPLATE, BridgeGenerationSuccessorObserveRequest,
    BridgeGenerationSuccessorObserveResponse,
};
#[cfg(any(windows, test))]
use profile_platform_primitives::UnixMillis;
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
use profile_platform_primitives::{CorrelationId, GenerationId, ProfileId, TenantId};
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
use session_domain::ProfileLease;
use std::fmt;
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
const MAX_UPLOAD_CAPABILITY_RESPONSE_BYTES: usize = 16_384;
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
const MAX_COMMIT_RESPONSE_BYTES: usize = 1_024;
#[cfg(any(windows, test))]
const MAX_OBSERVE_RESPONSE_BYTES: usize = 256;
const MAX_SIGNED_UPLOAD_URL_BYTES: usize = 8_192;
const MAX_SIGNED_UPLOAD_HEADERS: usize = 16;
const MAX_SIGNED_UPLOAD_HEADER_NAME_BYTES: usize = 128;
const MAX_SIGNED_UPLOAD_HEADER_VALUE_BYTES: usize = 1_024;
const MAX_UPLOAD_CAPABILITY_EXPIRES_SECONDS: u32 = 300;
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
static SAVE_REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Evidence-driven post-commit local completion, never a new server write grant.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestartExactLocalCompletion {
    NoCanonicalCheckpoint,
    /// Verified local source exists, but no cloud effect has been proved.
    /// Requires a *new* D1 affirmative decision and fresh writer fence.
    LocalUnsyncedAuthorizedAwaitingFirstSeal,
    /// Fresh N launch claim, independent D1 nonapplication and locally
    /// verifiable original rescue bytes. Actual editing journal still pending.
    NativeRescueRequired,
    NotActiveExact,
    /// D1 positively proved nonapplication; exact same-attempt resume is still pending.
    RetryDecisionConfirmedAwaitingResumption,
    RetryDecisionBlocked,
    ServerSelectedDifferentGeneration,
    ActiveExactLocalReady,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(windows, test))]
pub enum RestartExactLocalCompletionError {
    LocalEvidenceChanged,
    NativeSnapshotTooLarge,
    PreSealTransport,
    PreSealResponseUncertain,
    PreSealRejected,
    PreSealUnavailable,
    WriterOrLockUnresolved,
    BindingOrRetirementFailed,
    /// Signed PUT or commit outcome is uncertain; never discard original bytes.
    UploadOrCommitUncertain,
    ControlPlane(ShippingControlPlaneError),
}

#[cfg(any(windows, test))]
impl RestartExactLocalCompletionError {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::LocalEvidenceChanged => "P3_RECOVERY_LOCAL_EVIDENCE_CHANGED",
            Self::NativeSnapshotTooLarge => "P3_RECOVERY_NATIVE_SNAPSHOT_TOO_LARGE",
            Self::PreSealTransport => "P3_RECOVERY_PRESEAL_TRANSPORT_UNKNOWN",
            Self::PreSealResponseUncertain => "P3_RECOVERY_PRESEAL_RESPONSE_UNCERTAIN",
            Self::PreSealRejected => "P3_RECOVERY_PRESEAL_REJECTED",
            Self::PreSealUnavailable => "P3_RECOVERY_PRESEAL_UNAVAILABLE",
            Self::WriterOrLockUnresolved => "P3_RECOVERY_WRITER_UNRESOLVED",
            Self::BindingOrRetirementFailed => "P3_RECOVERY_LOCAL_COMPLETION_BLOCKED",
            Self::UploadOrCommitUncertain => "P3_RECOVERY_UPLOAD_OR_COMMIT_UNCERTAIN",
            Self::ControlPlane(_) => "P3_RECOVERY_CLOUD_OBSERVATION_FAILED",
        }
    }
}

#[cfg(any(windows, test))]
fn first_seal_recovery_failure(
    error: SaveAttemptEvidenceError,
) -> RestartExactLocalCompletionError {
    match error {
        SaveAttemptEvidenceError::SnapshotTooLarge => {
            RestartExactLocalCompletionError::NativeSnapshotTooLarge
        }
        SaveAttemptEvidenceError::WriteAdmissionTransport => {
            RestartExactLocalCompletionError::PreSealTransport
        }
        SaveAttemptEvidenceError::WriteAdmissionResponseUncertain => {
            RestartExactLocalCompletionError::PreSealResponseUncertain
        }
        SaveAttemptEvidenceError::WriteAdmissionRejected => {
            RestartExactLocalCompletionError::PreSealRejected
        }
        SaveAttemptEvidenceError::WriteAdmissionUnavailable => {
            RestartExactLocalCompletionError::PreSealUnavailable
        }
        _ => RestartExactLocalCompletionError::LocalEvidenceChanged,
    }
}

/// Read-only evidence about the exact retained save attempt after restart.
/// No variant is a retry capability, a new lease, local browser readiness,
/// or a claim that `CLOUD_SAVED` has been reached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(windows, test))]
pub enum RestartExactCommitObservation {
    /// No canonical exact checkpoint was discovered. This does NOT overrule
    /// the independent conservative guard for torn/pending siblings.
    NoCanonicalCheckpoint,
    /// Exact immutable successor is authoritative ACTIVE in D1/R2. Local
    /// readiness, owned cleanup and checkpoint retirement are still required.
    ActiveExact,
    /// NOT ACTIVE_EXACT: may mean a foreign/newer pointer, a changed record
    /// or an unapplied attempt. NEVER treat this as retry authorization.
    NotActiveExact,
}

#[derive(Debug, Eq, PartialEq)]
pub enum GenerationSuccessorControlError<S> {
    WriteAdmission(S),
    ControlPlane(ShippingControlPlaneError),
}

impl<S: fmt::Display> fmt::Display for GenerationSuccessorControlError<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WriteAdmission(error) => {
                write!(formatter, "generation write admission failed: {error}")
            }
            Self::ControlPlane(error) => {
                write!(formatter, "generation successor control failed: {error}")
            }
        }
    }
}

impl<S: std::error::Error> std::error::Error for GenerationSuccessorControlError<S> {}

/// Typed machine client for the P3 successor endpoints.
///
/// It is intentionally not a coordinator. The live coordinator remains the sole lease/fence and
/// write-admission owner; this adapter only serializes the canonical successor request and
/// delegates sealing material back to that existing owner.
#[cfg(any(test, feature = "synthetic-test-bin"))]
pub struct ControlPlaneGenerationSuccessor<'a, T, S> {
    transport: T,
    sealer: &'a mut S,
}

#[cfg(any(test, feature = "synthetic-test-bin"))]
impl<'a, T, S> ControlPlaneGenerationSuccessor<'a, T, S> {
    #[must_use]
    pub const fn new(transport: T, sealer: &'a mut S) -> Self {
        Self { transport, sealer }
    }
}

#[cfg(any(test, feature = "synthetic-test-bin"))]
impl<T, S> GenerationWriteAdmissionPort for ControlPlaneGenerationSuccessor<'_, T, S>
where
    S: GenerationWriteAdmissionPort,
{
    type Error = GenerationSuccessorControlError<S::Error>;

    fn admit_write(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        base_generation_id: &GenerationId,
        generation_id: &GenerationId,
        plaintext_digest: [u8; 32],
    ) -> Result<GenerationWriteAdmission, Self::Error> {
        self.sealer
            .admit_write(
                tenant_id,
                profile_id,
                base_generation_id,
                generation_id,
                plaintext_digest,
            )
            .map_err(GenerationSuccessorControlError::WriteAdmission)
    }
}

#[cfg(any(test, feature = "synthetic-test-bin"))]
impl<T, S> GenerationSuccessorControlPort for ControlPlaneGenerationSuccessor<'_, T, S>
where
    T: MachineHttpPort,
    S: GenerationWriteAdmissionPort,
{
    fn upload_authorization(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        base_generation_id: &GenerationId,
        prepared: &PreparedDirtyGeneration,
        lease: &ProfileLease,
    ) -> Result<GenerationUploadAuthorization, Self::Error> {
        let request = successor_request(base_generation_id, prepared, lease)?;
        let response = post_json(
            &mut self.transport,
            &successor_path(
                BRIDGE_PROFILE_GENERATION_UPLOAD_CAPABILITY_PATH_TEMPLATE,
                tenant_id,
                profile_id,
            ),
            &request,
        )?;
        if response.len() > MAX_UPLOAD_CAPABILITY_RESPONSE_BYTES {
            return Err(control_error(ShippingControlPlaneError::InvalidResponse));
        }
        let decoded = serde_json::from_slice::<BridgeGenerationUploadCapabilityResponse>(&response)
            .map_err(|_| control_error(ShippingControlPlaneError::InvalidResponse))?;
        decode_upload_authorization(decoded)
    }

    fn commit_successor(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        base_generation_id: &GenerationId,
        prepared: &PreparedDirtyGeneration,
        lease: &ProfileLease,
    ) -> Result<GenerationSuccessorCommitOutcome, Self::Error> {
        let request = successor_request(base_generation_id, prepared, lease)?;
        let response = post_json(
            &mut self.transport,
            &successor_path(
                BRIDGE_PROFILE_GENERATION_COMMIT_PATH_TEMPLATE,
                tenant_id,
                profile_id,
            ),
            &request,
        )?;
        if response.len() > MAX_COMMIT_RESPONSE_BYTES {
            return Err(control_error(ShippingControlPlaneError::InvalidResponse));
        }
        let decoded = serde_json::from_slice::<BridgeGenerationSuccessorCommitResponse>(&response)
            .map_err(|_| control_error(ShippingControlPlaneError::InvalidResponse))?;
        Ok(match decoded.outcome {
            BridgeGenerationSuccessorCommitOutcomeDto::Activated => {
                GenerationSuccessorCommitOutcome::Activated
            }
            BridgeGenerationSuccessorCommitOutcomeDto::AlreadyActive => {
                GenerationSuccessorCommitOutcome::AlreadyActive
            }
        })
    }
}

/// Streaming successor for the one CLOSED native CURRENT. The request,
/// signed R2 upload, server verification, Coordinator witness and atomic
/// D1 CAS are the SAME existing generation-successor contract. Only the
/// BPGC body source is a verified file instead of an in-memory Vec.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn publish_closed_streamed_successor<T, U, C>(
    tenant: &TenantId,
    profile: &ProfileId,
    base: &GenerationId,
    candidate: &GenerationId,
    encrypted: &crate::generation_snapshot::ClosedProfileEncryptedStream,
    lease: &ProfileLease,
    coordinator: &SharedControlPlaneCoordinator<C>,
    transport: &mut T,
    uploader: &mut U,
) -> Result<(), ShippingControlPlaneError>
where
    T: MachineHttpPort,
    U: SignedGenerationObjectStreamPutPort,
    C: MachineHttpPort,
{
    if lease.tenant_id() != tenant
        || lease.profile_id() != profile
        || lease.epoch() == 0
        || candidate == base
        || encrypted.metadata().tenant_id() != tenant
        || encrypted.metadata().profile_id() != profile
        || encrypted.metadata().generation_id() != candidate
        || encrypted.metadata().base_generation_id() != Some(base)
    {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    let metadata_digest = lower_hex_stream(&encrypted.metadata_digest());
    let container_digest = lower_hex_stream(&encrypted.container_digest());
    let object_key = encrypted.object_key();
    let request = BridgeProfileGenerationSuccessorRequest::new(
        base.as_str(),
        candidate.as_str(),
        &object_key,
        &metadata_digest,
        &container_digest,
        encrypted.container_bytes(),
        lease.session_id().as_str(),
        lease.fencing_token().as_str(),
        lease.epoch(),
    );
    let post = |transport: &mut T, path: &str, body: &BridgeProfileGenerationSuccessorRequest| {
        post_json::<T, core::convert::Infallible, _>(transport, path, body).map_err(|reason| {
            match reason {
                GenerationSuccessorControlError::ControlPlane(error) => error,
                GenerationSuccessorControlError::WriteAdmission(never) => match never {},
            }
        })
    };
    let upload_path = successor_path(
        BRIDGE_PROFILE_GENERATION_UPLOAD_CAPABILITY_PATH_TEMPLATE,
        tenant,
        profile,
    );
    let authorization =
        |transport: &mut T| -> Result<GenerationUploadAuthorization, ShippingControlPlaneError> {
            let response = post(transport, &upload_path, &request)?;
            if response.len() > MAX_UPLOAD_CAPABILITY_RESPONSE_BYTES {
                return Err(ShippingControlPlaneError::InvalidResponse);
            }
            let parsed: BridgeGenerationUploadCapabilityResponse =
                serde_json::from_slice(&response)
                    .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
            decode_upload_authorization::<core::convert::Infallible>(parsed).map_err(|reason| {
                match reason {
                    GenerationSuccessorControlError::ControlPlane(error) => error,
                    GenerationSuccessorControlError::WriteAdmission(never) => match never {},
                }
            })
        };
    use crate::user_diagnostics::report::{self, Stage};
    let started = std::time::Instant::now();
    let authorization_result = authorization(transport)?;
    report::record_generation_phase(Stage::SyncUploadAuthorization, started);
    match authorization_result {
        GenerationUploadAuthorization::Verified => {}
        GenerationUploadAuthorization::UploadRequired(capability) => {
            let mut exact = encrypted
                .verified_file()
                .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
            let started = std::time::Instant::now();
            uploader
                .put_verified_stream(&capability, &mut exact)
                .map_err(|_| ShippingControlPlaneError::Transport)?;
            report::record_generation_phase(Stage::SyncObjectPut, started);
            // A completed HTTP PUT is NOT verified storage.
            let started = std::time::Instant::now();
            if !matches!(
                authorization(transport)?,
                GenerationUploadAuthorization::Verified
            ) {
                return Err(ShippingControlPlaneError::HttpServerUncertain);
            }
            report::record_generation_phase(Stage::SyncObjectVerify, started);
        }
    }
    coordinator.with_successor_commit(lease, || {
        let commit_path = successor_path(
            BRIDGE_PROFILE_GENERATION_COMMIT_PATH_TEMPLATE,
            tenant,
            profile,
        );
        let started = std::time::Instant::now();
        let committed = post(transport, &commit_path, &request).and_then(|response| {
            if response.len() > MAX_COMMIT_RESPONSE_BYTES {
                return Err(ShippingControlPlaneError::InvalidResponse);
            }
            serde_json::from_slice::<BridgeGenerationSuccessorCommitResponse>(&response)
                .map_err(|_| ShippingControlPlaneError::InvalidResponse)
        });
        if committed.is_ok() {
            report::record_generation_phase(Stage::SyncCommitRequest, started);
            return Ok(());
        }
        // Lost reply might follow a real D1 CAS. Only exact read-only D1
        // ACTIVE_EXACT observation of this original object grants completion.
        let observation = BridgeGenerationSuccessorObserveRequest {
            base_generation_id: base.as_str().to_owned(),
            generation_id: candidate.as_str().to_owned(),
            object_key,
            metadata_digest,
            container_digest,
            container_bytes: encrypted.container_bytes(),
        };
        let started = std::time::Instant::now();
        let bytes = post_json::<T, core::convert::Infallible, _>(
            transport,
            &successor_path(
                BRIDGE_PROFILE_GENERATION_OBSERVE_PATH_TEMPLATE,
                tenant,
                profile,
            ),
            &observation,
        )
        .map_err(|reason| match reason {
            GenerationSuccessorControlError::ControlPlane(error) => error,
            GenerationSuccessorControlError::WriteAdmission(never) => match never {},
        })?;
        if bytes.len() > MAX_OBSERVE_RESPONSE_BYTES {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let observed: BridgeGenerationSuccessorObserveResponse = serde_json::from_slice(&bytes)
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        if !observed.active_exact {
            return Err(ShippingControlPlaneError::HttpServerUncertain);
        }
        report::record_generation_phase(Stage::SyncCommitObserve, started);
        Ok(())
    })
}

#[cfg(any(windows, test))]
fn lower_hex_stream(input: &[u8; 32]) -> String {
    input.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reuse the EXISTING read-only D1 exact-successor observation after an
/// ambiguous local-first Sync response. This never uploads, commits, retries
/// an unknown mutation, creates a candidate or changes CURRENT.
#[cfg(windows)]
#[cfg(test)]
pub(crate) fn observe_closed_current_exact<T: MachineHttpPort>(
    tenant: &TenantId,
    profile: &ProfileId,
    base: &GenerationId,
    prepared: &PreparedDirtyGeneration,
    transport: &mut T,
) -> Result<bool, ShippingControlPlaneError> {
    let request = BridgeGenerationSuccessorObserveRequest {
        base_generation_id: base.as_str().to_owned(),
        generation_id: prepared
            .sealed()
            .metadata()
            .generation_id()
            .as_str()
            .to_owned(),
        object_key: prepared.object_key(),
        metadata_digest: prepared.metadata_digest().to_owned(),
        container_digest: prepared.container_digest().to_owned(),
        container_bytes: u64::try_from(prepared.sealed().container().len())
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?,
    };
    let bytes = post_json::<T, core::convert::Infallible, _>(
        transport,
        &successor_path(
            BRIDGE_PROFILE_GENERATION_OBSERVE_PATH_TEMPLATE,
            tenant,
            profile,
        ),
        &request,
    )
    .map_err(|error| match error {
        GenerationSuccessorControlError::ControlPlane(reason) => reason,
        GenerationSuccessorControlError::WriteAdmission(never) => match never {},
    })?;
    if bytes.len() > MAX_OBSERVE_RESPONSE_BYTES {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    let observed: BridgeGenerationSuccessorObserveResponse =
        serde_json::from_slice(&bytes).map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
    Ok(observed.active_exact)
}

/// Discover one durable exact checkpoint without requiring a surviving in-memory
/// successor/lease and observe the server's exact active-generation descriptor.
/// Only the signed-in machine transport is used; this function NEVER replays the
/// predecessor fence and NEVER uploads, commits, deletes or infers Saved. A
/// a NOT ACTIVE_EXACT observation leaves original bytes and attempt untouched.
/// This result cannot authorize a retry; server-positive authorization must be
/// implemented separately in the existing D1 owner before any resume/commit.
#[cfg(test)]
pub fn observe_discovered_successor_after_restart<T: MachineHttpPort>(
    root: &MaterializationRoot,
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    transport: &mut T,
) -> Result<RestartExactCommitObservation, ShippingControlPlaneError> {
    let attempt = discover_unresolved_streaming_exact_save_attempt(root, tenant_id, profile_id)
        .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
    match attempt {
        Some(attempt) => observe_verified_streamed_attempt(
            tenant_id, profile_id, &attempt, transport,
        )
        .map(|active| {
            if active {
                RestartExactCommitObservation::ActiveExact
            } else {
                RestartExactCommitObservation::NotActiveExact
            }
        }),
        None => Ok(RestartExactCommitObservation::NoCanonicalCheckpoint),
    }
}

/// Complete only an EXACT D1-committed N+1 on the same device, following
/// current ACL/CNG authentication and a FRESH coordinator Profile writer claim.
/// Never invoke PUT, D1 commit, rekey, cloud rollback or a second candidate.
/// Unknown, mutated, foreign or native-writer-owned bytes remain untouched.
#[cfg(any(windows, test))]
pub(crate) fn complete_active_exact_after_restart<T: MachineHttpPort>(
    root: &MaterializationRoot,
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    selected_generation: &GenerationId,
    fresh_lease: &ProfileLease,
    transport: &mut T,
) -> Result<RestartExactLocalCompletion, RestartExactLocalCompletionError> {
    if fresh_lease.tenant_id() != tenant_id
        || fresh_lease.profile_id() != profile_id
        || fresh_lease.epoch() == 0
    {
        return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
    }
    // An interrupted managed edit intentionally has a changed native
    // inventory. It is NOT ordinary LOCAL_UNSYNCED, and must not attempt
    // cloud first-seal until a fresh browser rescue closes cleanly.
    if native_rescue_interrupted_under_fresh_lease(
        root,
        tenant_id,
        profile_id,
        selected_generation,
        fresh_lease,
    )
    .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?
    {
        let verdict = request_local_unsynced_retry_decision(
            tenant_id,
            profile_id,
            selected_generation,
            fresh_lease,
            transport,
        )
        .map_err(RestartExactLocalCompletionError::ControlPlane)?;
        return Ok(match verdict {
            BridgeGenerationSuccessorRetryVerdict::NotAppliedRetryable => {
                RestartExactLocalCompletion::NativeRescueRequired
            }
            BridgeGenerationSuccessorRetryVerdict::Blocked => {
                RestartExactLocalCompletion::RetryDecisionBlocked
            }
        });
    }
    // Inspect the ONE canonical BPAT with bounded memory before the legacy
    // lone-intent classifier: a 512 MiB verified checkpoint must not hit the
    // old full-ciphertext 64 MiB read. This is still the SAME completion owner.
    if let Ok(Some(streamed)) =
        discover_unresolved_streaming_exact_save_attempt(root, tenant_id, profile_id)
    {
        return complete_streamed_exact_under_fresh_claim(
            root,
            tenant_id,
            profile_id,
            selected_generation,
            fresh_lease,
            streamed,
            transport,
        );
    }
    let pending = classify_scoped_pending_save_evidence(root, tenant_id, profile_id)
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    if matches!(pending, ScopedPendingSaveEvidence::Exact(_)) {
        // A legacy Vec inspector may never overrule a failed streamed
        // identity/digest/inventory check. Large BPATs must not allocate.
        return Err(RestartExactLocalCompletionError::LocalEvidenceChanged);
    }
    let attempt = match pending {
        ScopedPendingSaveEvidence::None => {
            return Ok(RestartExactLocalCompletion::NoCanonicalCheckpoint);
        }
        ScopedPendingSaveEvidence::LocalUnsynced {
            base_generation,
            prior_epoch,
        } => {
            if fresh_lease.epoch() <= prior_epoch {
                return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
            }
            if &base_generation != selected_generation {
                return Ok(RestartExactLocalCompletion::ServerSelectedDifferentGeneration);
            }
            if !local_unsynced_matches_fresh_lease(
                root,
                tenant_id,
                profile_id,
                &base_generation,
                fresh_lease,
            )
            .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?
            {
                return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
            }
            let verdict = request_local_unsynced_retry_decision(
                tenant_id,
                profile_id,
                &base_generation,
                fresh_lease,
                transport,
            )
            .map_err(RestartExactLocalCompletionError::ControlPlane)?;
            // No N+1 or PUT exists: original native bytes and intent remain.
            return Ok(match verdict {
                BridgeGenerationSuccessorRetryVerdict::NotAppliedRetryable => {
                    RestartExactLocalCompletion::LocalUnsyncedAuthorizedAwaitingFirstSeal
                }
                BridgeGenerationSuccessorRetryVerdict::Blocked => {
                    RestartExactLocalCompletion::RetryDecisionBlocked
                }
            });
        }
        ScopedPendingSaveEvidence::Exact(attempt) => *attempt,
    };
    if attempt.successor_id() != selected_generation.as_str() {
        if attempt.base_generation_id() != selected_generation.as_str() {
            return Ok(RestartExactLocalCompletion::ServerSelectedDifferentGeneration);
        }
        if fresh_lease.epoch() <= attempt.prior_epoch()
            || !attempt.matches_fresh_device(fresh_lease)
        {
            return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
        }
        let verdict =
            request_fresh_retry_decision(tenant_id, profile_id, &attempt, fresh_lease, transport)
                .map_err(RestartExactLocalCompletionError::ControlPlane)?;
        return Ok(match verdict {
            BridgeGenerationSuccessorRetryVerdict::NotAppliedRetryable => {
                RestartExactLocalCompletion::RetryDecisionConfirmedAwaitingResumption
            }
            BridgeGenerationSuccessorRetryVerdict::Blocked => {
                RestartExactLocalCompletion::RetryDecisionBlocked
            }
        });
    }
    let active = observe_verified_exact_attempt(tenant_id, profile_id, &attempt, transport)
        .map_err(RestartExactLocalCompletionError::ControlPlane)?;
    if !active {
        return Ok(RestartExactLocalCompletion::NotActiveExact);
    }

    let base_generation = GenerationId::parse(attempt.base_generation_id())
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    let base = root
        .open_generation(tenant_id, profile_id, &base_generation)
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    let candidate = root
        .open_generation(tenant_id, profile_id, selected_generation)
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    if !matches!(browser_writer_locks_absent(&base), Ok(true))
        || !matches!(browser_writer_locks_absent(&candidate), Ok(true))
    {
        return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
    }
    // Existing root-wide OS admission and same-device interrupted-lock path.
    // Do not remove browser parent.lock, previous content or another writer.
    let lock =
        match BridgeWorkspaceLock::acquire(&base, fresh_lease.device_id(), fresh_lease.epoch()) {
            Ok(value) => value,
            Err(LocalProfileError::LockBusy) => BridgeWorkspaceLock::recover_interrupted_launch(
                &base,
                fresh_lease.device_id(),
                fresh_lease.epoch(),
            )
            .map_err(|_| RestartExactLocalCompletionError::WriterOrLockUnresolved)?,
            Err(_) => return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved),
        };
    // Always attempt to release the *new* owned marker even when evidence
    // or binding validation fails. Failure keeps the durable checkpoint.
    let local_result = (|| {
        // Revalidate under the OS-backed admission before publishing.
        let verified = discover_unresolved_exact_save_attempt(root, tenant_id, profile_id)
            .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?
            .ok_or(RestartExactLocalCompletionError::LocalEvidenceChanged)?;
        if verified.successor_id() != attempt.successor_id()
            || verified.container_digest() != attempt.container_digest()
            || verified.ciphertext() != attempt.ciphertext()
            || !matches!(browser_writer_locks_absent(&base), Ok(true))
            || !matches!(browser_writer_locks_absent(&candidate), Ok(true))
        {
            return Err(RestartExactLocalCompletionError::LocalEvidenceChanged);
        }
        // A crash after publishing the immutable ciphertext checkpoint but
        // before retiring LOCAL_UNSYNCED may leave BOTH exact original records.
        // The original source/old-lease fingerprints were checked by the
        // discoverer under this fresh OS admission; D1 ACTIVE_EXACT is proved.
        // Retire the small intent first, keeping the complete checkpoint
        // throughout binding, lock release and final exact retirement.
        retire_matching_local_unsynced_after_restart(root, tenant_id, profile_id, &verified)
            .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
        persist_committed_successor_binding(
            &candidate,
            tenant_id,
            profile_id,
            selected_generation,
            verified.container_digest(),
        )
        .map_err(|_| RestartExactLocalCompletionError::BindingOrRetirementFailed)?;
        Ok(verified)
    })();
    lock.release()
        .map_err(|_| RestartExactLocalCompletionError::WriterOrLockUnresolved)?;
    let verified = local_result?;
    retire_active_exact_attempt_after_restart(root, tenant_id, profile_id, &verified)
        .map_err(|_| RestartExactLocalCompletionError::BindingOrRetirementFailed)?;
    Ok(RestartExactLocalCompletion::ActiveExactLocalReady)
}

/// Bounded-memory implementation of the existing restart-completion owner.
/// The server-selected generation, fresh CNG/ACL/coordinator claim, native
/// OS admission and D1 ACTIVE_EXACT still decide whether Open is allowed.
#[cfg(any(windows, test))]
#[allow(clippy::too_many_arguments)]
fn complete_streamed_exact_under_fresh_claim<T: MachineHttpPort>(
    root: &MaterializationRoot,
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    selected: &GenerationId,
    fresh_lease: &ProfileLease,
    mut original: ReadOnlyStreamedSaveAttempt,
    transport: &mut T,
) -> Result<RestartExactLocalCompletion, RestartExactLocalCompletionError> {
    if original.successor_id() != selected.as_str() {
        if original.base_generation_id() != selected.as_str() {
            return Ok(RestartExactLocalCompletion::ServerSelectedDifferentGeneration);
        }
        if fresh_lease.epoch() <= original.original_epoch()
            || !original.original_device(fresh_lease)
        {
            return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
        }
        return Ok(
            match request_fresh_retry_decision_streamed(
                tenant_id,
                profile_id,
                &original,
                fresh_lease,
                transport,
            )
            .map_err(RestartExactLocalCompletionError::ControlPlane)?
            {
                BridgeGenerationSuccessorRetryVerdict::NotAppliedRetryable => {
                    RestartExactLocalCompletion::RetryDecisionConfirmedAwaitingResumption
                }
                BridgeGenerationSuccessorRetryVerdict::Blocked => {
                    RestartExactLocalCompletion::RetryDecisionBlocked
                }
            },
        );
    }
    if !observe_verified_streamed_attempt(tenant_id, profile_id, &original, transport)
        .map_err(RestartExactLocalCompletionError::ControlPlane)?
    {
        return Ok(RestartExactLocalCompletion::NotActiveExact);
    }
    let base_id = GenerationId::parse(original.base_generation_id())
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    let base = root
        .open_generation(tenant_id, profile_id, &base_id)
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    let candidate = root
        .open_generation(tenant_id, profile_id, selected)
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    if !matches!(browser_writer_locks_absent(&base), Ok(true))
        || !matches!(browser_writer_locks_absent(&candidate), Ok(true))
    {
        return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
    }
    let lock =
        match BridgeWorkspaceLock::acquire(&base, fresh_lease.device_id(), fresh_lease.epoch()) {
            Ok(value) => value,
            Err(LocalProfileError::LockBusy) => BridgeWorkspaceLock::recover_interrupted_launch(
                &base,
                fresh_lease.device_id(),
                fresh_lease.epoch(),
            )
            .map_err(|_| RestartExactLocalCompletionError::WriterOrLockUnresolved)?,
            Err(_) => return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved),
        };
    let local_result = (|| {
        // Two separately opened verified handles prevent a pathname swap
        // or mutation between pre-claim D1 observation and binding.
        let mut exact =
            discover_unresolved_streaming_exact_save_attempt(root, tenant_id, profile_id)
                .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?
                .ok_or(RestartExactLocalCompletionError::LocalEvidenceChanged)?;
        if exact.successor_id() != original.successor_id()
            || exact.base_generation_id() != original.base_generation_id()
            || exact.object_key() != original.object_key()
            || exact.metadata_digest() != original.metadata_digest()
            || exact.container_digest() != original.container_digest()
            || exact.container_bytes() != original.container_bytes()
            || !matches!(browser_writer_locks_absent(&base), Ok(true))
            || !matches!(browser_writer_locks_absent(&candidate), Ok(true))
            || original.ciphertext().recheck_and_rewind().is_err()
            || exact.ciphertext().recheck_and_rewind().is_err()
        {
            return Err(RestartExactLocalCompletionError::LocalEvidenceChanged);
        }
        retire_matching_streamed_local_unsynced_after_restart(root, tenant_id, profile_id, &exact)
            .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
        persist_committed_successor_binding(
            &candidate,
            tenant_id,
            profile_id,
            selected,
            exact.container_digest(),
        )
        .map_err(|_| RestartExactLocalCompletionError::BindingOrRetirementFailed)?;
        Ok(exact)
    })();
    lock.release()
        .map_err(|_| RestartExactLocalCompletionError::WriterOrLockUnresolved)?;
    let mut verified = local_result?;
    retire_active_streamed_attempt_after_restart(
        root,
        tenant_id,
        profile_id,
        selected,
        &mut verified,
    )
    .map_err(|_| RestartExactLocalCompletionError::BindingOrRetirementFailed)?;
    Ok(RestartExactLocalCompletion::ActiveExactLocalReady)
}

/// First-seal the ONE original locally durable, unsealed close only after a
/// fresh same-device D1-positive base proof. An interrupted complete clone may
/// be reused only if its exact original native inventory still matches.
/// Never delete an incomplete clone, invent N+2, replay old fence or start a
/// browser. The resulting checkpoint keeps original intent provenance so a
/// second power cut can safely resume the same N+1 through the existing
/// exact-checkpoint owner. This uses the CURRENT coordinator as sealer.
#[cfg(any(windows, test))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn resume_lone_local_unsynced_under_fresh_lease<T, U, K>(
    root: &MaterializationRoot,
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    selected_generation: &GenerationId,
    fresh_lease: &ProfileLease,
    sealer: &mut K,
    transport: &mut T,
    upload: &mut U,
) -> Result<bool, RestartExactLocalCompletionError>
where
    T: MachineHttpPort,
    U: SignedGenerationObjectStreamPutPort,
    K: GenerationWriteAdmissionPort,
{
    let selected = classify_scoped_pending_save_evidence(root, tenant_id, profile_id)
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    let ScopedPendingSaveEvidence::LocalUnsynced {
        base_generation,
        prior_epoch,
    } = selected
    else {
        return Err(RestartExactLocalCompletionError::LocalEvidenceChanged);
    };
    if base_generation != *selected_generation
        || fresh_lease.tenant_id() != tenant_id
        || fresh_lease.profile_id() != profile_id
        || fresh_lease.epoch() <= prior_epoch
    {
        return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
    }
    let candidate_id = deterministic_lone_unsynced_successor(
        root,
        tenant_id,
        profile_id,
        selected_generation,
        fresh_lease,
    )
    .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?
    .ok_or(RestartExactLocalCompletionError::WriterOrLockUnresolved)?;
    let source = root
        .open_generation(tenant_id, profile_id, selected_generation)
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    if !matches!(browser_writer_locks_absent(&source), Ok(true)) {
        return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
    }
    let lock =
        match BridgeWorkspaceLock::acquire(&source, fresh_lease.device_id(), fresh_lease.epoch()) {
            Ok(lock) => lock,
            Err(LocalProfileError::LockBusy) => BridgeWorkspaceLock::recover_interrupted_launch(
                &source,
                fresh_lease.device_id(),
                fresh_lease.epoch(),
            )
            .map_err(|_| RestartExactLocalCompletionError::WriterOrLockUnresolved)?,
            Err(_) => return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved),
        };
    let result = (|| {
        // A stale D1 read or pre-lock native inventory is never a write grant.
        // Reinspect exact scoped evidence under the existing OS admission.
        if !matches!(
            classify_scoped_pending_save_evidence(root, tenant_id, profile_id),
            Ok(ScopedPendingSaveEvidence::LocalUnsynced {
                base_generation: ref base,
                prior_epoch: previous
            }) if base == selected_generation && previous == prior_epoch
        ) || !matches!(browser_writer_locks_absent(&source), Ok(true))
            || deterministic_lone_unsynced_successor(
                root,
                tenant_id,
                profile_id,
                selected_generation,
                fresh_lease,
            )
            .ok()
            .flatten()
            .as_ref()
                != Some(&candidate_id)
        {
            return Err(RestartExactLocalCompletionError::LocalEvidenceChanged);
        }
        if request_local_unsynced_retry_decision(
            tenant_id,
            profile_id,
            selected_generation,
            fresh_lease,
            transport,
        )
        .map_err(RestartExactLocalCompletionError::ControlPlane)?
            != BridgeGenerationSuccessorRetryVerdict::NotAppliedRetryable
        {
            return Ok(false);
        }
        let inventory = source
            .inventory()
            .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
        // Check the exact canonical native+framing limit under the existing
        // writer lock BEFORE materializing any second Firefox workspace.
        // An oversized local browser is a policy refusal, not corrupt bytes;
        // the original LOCAL_UNSYNCED evidence remains available for rescue.
        WorkspaceSnapshotReader::new(&source, &inventory).map_err(|error| match error {
            GenerationSnapshotError::SnapshotTooLarge => {
                RestartExactLocalCompletionError::NativeSnapshotTooLarge
            }
            _ => RestartExactLocalCompletionError::LocalEvidenceChanged,
        })?;
        let record = LocalGenerationRecord::from_verified_unsynced_close(
            selected_generation.clone(),
            inventory.total_bytes(),
            UnixMillis::new(0),
        );
        let candidate = recover_local_unsynced_native_clone(
            &record,
            &source,
            root,
            tenant_id,
            profile_id,
            &candidate_id,
        )
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
        // First seal under CURRENT D1-positive lease. Original intent stays
        // until ACTIVE_EXACT local completion; torn BPAT stage is a blocker.
        persist_streaming_exact_save_attempt_from_lone_intent(
            root,
            &source,
            &candidate,
            fresh_lease,
            sealer,
        )
        .map_err(first_seal_recovery_failure)?;
        let mut verified =
            discover_unresolved_streaming_exact_save_attempt(root, tenant_id, profile_id)
                .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?
                .ok_or(RestartExactLocalCompletionError::LocalEvidenceChanged)?;
        if verified.successor_id() != candidate_id.as_str()
            || verified.base_generation_id() != selected_generation.as_str()
            || !verified.first_seal_under_current_lease(fresh_lease)
            || !verified.original_device(fresh_lease)
            || verified.ciphertext().recheck_and_rewind().is_err()
        {
            return Err(RestartExactLocalCompletionError::LocalEvidenceChanged);
        }
        Ok(true)
    })();
    // Never retain a synthetic writer marker across a failure. If releasing
    // its exact ownership fails, checkpoint/intent remain a hard blocker.
    lock.release()
        .map_err(|_| RestartExactLocalCompletionError::WriterOrLockUnresolved)?;
    if !result? {
        return Ok(false);
    }
    // Perform ordinary freshly fenced upload and atomic D1 commit through the
    // EXISTING exact-checkpoint owner (which takes its own OS admission).
    // The source-N launch still remains blocked until next ACTIVE_EXACT claim.
    resume_exact_successor_under_fresh_lease(
        root,
        tenant_id,
        profile_id,
        selected_generation,
        fresh_lease,
        transport,
        upload,
    )
}

/// Resume ONLY the original unchanged N+1 ciphertext under a fresh writer.
/// The D1-positive retry decision is re-checked while the existing Bridge OS
/// workspace admission is held. Upload and commit perform their independent
/// live ACL/fence/CAS validation. Even after a successful commit, the original
/// checkpoint is retained; a NEW server-selected N+1 claim must complete
/// ACTIVE_EXACT local binding before any browser Open or Saved is allowed.
/// Never reconstruct a candidate, reuse an old fence or return a signed URL.
#[cfg(any(windows, test))]
pub(crate) fn resume_exact_successor_under_fresh_lease<T, U>(
    root: &MaterializationRoot,
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    selected_generation: &GenerationId,
    fresh_lease: &ProfileLease,
    transport: &mut T,
    upload: &mut U,
) -> Result<bool, RestartExactLocalCompletionError>
where
    T: MachineHttpPort,
    U: SignedGenerationObjectStreamPutPort,
{
    if fresh_lease.tenant_id() != tenant_id
        || fresh_lease.profile_id() != profile_id
        || fresh_lease.epoch() == 0
    {
        return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
    }
    let mut original =
        discover_unresolved_streaming_exact_save_attempt(root, tenant_id, profile_id)
            .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?
            .ok_or(RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    if original.base_generation_id() != selected_generation.as_str()
        || (fresh_lease.epoch() <= original.original_epoch()
            && !original.first_seal_under_current_lease(fresh_lease))
        || !original.original_device(fresh_lease)
    {
        return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
    }
    let source = root
        .open_generation(tenant_id, profile_id, selected_generation)
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    let candidate_id = GenerationId::parse(original.successor_id())
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    let candidate = root
        .open_generation(tenant_id, profile_id, &candidate_id)
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    if !matches!(browser_writer_locks_absent(&source), Ok(true))
        || !matches!(browser_writer_locks_absent(&candidate), Ok(true))
    {
        return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
    }
    let lock =
        match BridgeWorkspaceLock::acquire(&source, fresh_lease.device_id(), fresh_lease.epoch()) {
            Ok(lock) => lock,
            Err(LocalProfileError::LockBusy) => BridgeWorkspaceLock::recover_interrupted_launch(
                &source,
                fresh_lease.device_id(),
                fresh_lease.epoch(),
            )
            .map_err(|_| RestartExactLocalCompletionError::WriterOrLockUnresolved)?,
            Err(_) => return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved),
        };
    let result = (|| {
        // No cloud effect may be based on pre-lock evidence alone.
        let mut exact =
            discover_unresolved_streaming_exact_save_attempt(root, tenant_id, profile_id)
                .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?
                .ok_or(RestartExactLocalCompletionError::LocalEvidenceChanged)?;
        if exact.base_generation_id() != original.base_generation_id()
            || exact.successor_id() != original.successor_id()
            || exact.object_key() != original.object_key()
            || exact.metadata_digest() != original.metadata_digest()
            || exact.container_digest() != original.container_digest()
            || !matches!(browser_writer_locks_absent(&source), Ok(true))
            || !matches!(browser_writer_locks_absent(&candidate), Ok(true))
        {
            return Err(RestartExactLocalCompletionError::LocalEvidenceChanged);
        }
        // Both original file handles were independently SHA-256 verified
        // under the current Bridge OS writer admission.
        if original.ciphertext().recheck_and_rewind().is_err()
            || exact.ciphertext().recheck_and_rewind().is_err()
            || original.container_bytes() != exact.container_bytes()
        {
            return Err(RestartExactLocalCompletionError::LocalEvidenceChanged);
        }
        Ok(publish_streamed_exact_under_writer(
            tenant_id,
            profile_id,
            selected_generation,
            &mut exact,
            fresh_lease,
            transport,
            upload,
        )?
        .is_some())
    })();
    lock.release()
        .map_err(|_| RestartExactLocalCompletionError::WriterOrLockUnresolved)?;
    result
}

/// Upload and commit exactly the already verified BPAT ciphertext while the
/// ONE existing Bridge writer admission is held. Neither this helper nor the
/// D1 retry decision is a second lease or storage state machine. Current
/// ACL/fence/pointer and independent R2 verification remain server-owned.
#[cfg(any(windows, test))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn publish_streamed_exact_under_writer<T, U>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    selected_generation: &GenerationId,
    exact: &mut ReadOnlyStreamedSaveAttempt,
    fresh_lease: &ProfileLease,
    transport: &mut T,
    upload: &mut U,
) -> Result<Option<CommittedGenerationSuccessor>, RestartExactLocalCompletionError>
where
    T: MachineHttpPort,
    U: SignedGenerationObjectStreamPutPort,
{
    if fresh_lease.tenant_id() != tenant_id
        || fresh_lease.profile_id() != profile_id
        || fresh_lease.epoch() == 0
        || exact.base_generation_id() != selected_generation.as_str()
        || !exact.original_device(fresh_lease)
        || (fresh_lease.epoch() < exact.original_epoch())
        || (fresh_lease.epoch() == exact.original_epoch() && !exact.original_lease(fresh_lease))
    {
        return Err(RestartExactLocalCompletionError::WriterOrLockUnresolved);
    }
    exact
        .ciphertext()
        .recheck_and_rewind()
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    if request_fresh_retry_decision_streamed(tenant_id, profile_id, exact, fresh_lease, transport)
        .map_err(RestartExactLocalCompletionError::ControlPlane)?
        != BridgeGenerationSuccessorRetryVerdict::NotAppliedRetryable
    {
        // This is a valid HTTP 2xx with a DENIED D1 decision, not a
        // transport outage or an upload/commit failure. Retain N+1.
        eprintln!("BRIDGE_SAVE_CONTROL_DECISION=RETRY_BLOCKED;NEXT_SAFE_STEP=PRESERVE_LOCAL_BYTES");
        return Ok(None);
    }
    let request = BridgeProfileGenerationSuccessorRequest::new(
        exact.base_generation_id(),
        exact.successor_id(),
        exact.object_key(),
        exact.metadata_digest(),
        exact.container_digest(),
        exact.container_bytes(),
        fresh_lease.session_id().as_str(),
        fresh_lease.fencing_token().as_str(),
        fresh_lease.epoch(),
    );
    let authorization = |transport: &mut T| {
        let bytes = post_json::<T, core::convert::Infallible, _>(
            transport,
            &successor_path(
                BRIDGE_PROFILE_GENERATION_UPLOAD_CAPABILITY_PATH_TEMPLATE,
                tenant_id,
                profile_id,
            ),
            &request,
        )
        .map_err(|error| match error {
            GenerationSuccessorControlError::ControlPlane(reason) => {
                RestartExactLocalCompletionError::ControlPlane(reason)
            }
            GenerationSuccessorControlError::WriteAdmission(never) => match never {},
        })?;
        if bytes.len() > MAX_UPLOAD_CAPABILITY_RESPONSE_BYTES {
            return Err(RestartExactLocalCompletionError::ControlPlane(
                ShippingControlPlaneError::InvalidResponse,
            ));
        }
        let decoded = serde_json::from_slice::<BridgeGenerationUploadCapabilityResponse>(&bytes)
            .map_err(|_| {
                RestartExactLocalCompletionError::ControlPlane(
                    ShippingControlPlaneError::InvalidResponse,
                )
            })?;
        decode_upload_authorization::<core::convert::Infallible>(decoded).map_err(|error| {
            match error {
                GenerationSuccessorControlError::ControlPlane(reason) => {
                    RestartExactLocalCompletionError::ControlPlane(reason)
                }
                GenerationSuccessorControlError::WriteAdmission(never) => match never {},
            }
        })
    };
    use crate::user_diagnostics::report::{self, Stage};
    let started = std::time::Instant::now();
    let authorization_result = authorization(transport)?;
    report::record_generation_phase(Stage::SyncUploadAuthorization, started);
    match authorization_result {
        GenerationUploadAuthorization::Verified => {}
        GenerationUploadAuthorization::UploadRequired(capability) => {
            let started = std::time::Instant::now();
            upload
                .put_verified_stream(&capability, exact.ciphertext())
                .map_err(|_| RestartExactLocalCompletionError::UploadOrCommitUncertain)?;
            report::record_generation_phase(Stage::SyncObjectPut, started);
            let started = std::time::Instant::now();
            if !matches!(
                authorization(transport)?,
                GenerationUploadAuthorization::Verified
            ) {
                return Err(RestartExactLocalCompletionError::UploadOrCommitUncertain);
            }
            report::record_generation_phase(Stage::SyncObjectVerify, started);
        }
    }
    // Existing Worker independently rechecks the exact uploaded R2
    // descriptor and fresh coordinator fence before its atomic D1 commit.
    let started = std::time::Instant::now();
    let response = post_json::<T, core::convert::Infallible, _>(
        transport,
        &successor_path(
            BRIDGE_PROFILE_GENERATION_COMMIT_PATH_TEMPLATE,
            tenant_id,
            profile_id,
        ),
        &request,
    )
    .map_err(|error| match error {
        GenerationSuccessorControlError::ControlPlane(reason) => {
            RestartExactLocalCompletionError::ControlPlane(reason)
        }
        GenerationSuccessorControlError::WriteAdmission(never) => match never {},
    })?;
    if response.len() > MAX_COMMIT_RESPONSE_BYTES {
        return Err(RestartExactLocalCompletionError::ControlPlane(
            ShippingControlPlaneError::InvalidResponse,
        ));
    }
    let committed = serde_json::from_slice::<BridgeGenerationSuccessorCommitResponse>(&response)
        .map_err(|_| {
            RestartExactLocalCompletionError::ControlPlane(
                ShippingControlPlaneError::InvalidResponse,
            )
        })?;
    report::record_generation_phase(Stage::SyncCommitRequest, started);
    exact
        .ciphertext()
        .recheck_and_rewind()
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    let outcome = match committed.outcome {
        BridgeGenerationSuccessorCommitOutcomeDto::Activated => {
            GenerationSuccessorCommitOutcome::Activated
        }
        BridgeGenerationSuccessorCommitOutcomeDto::AlreadyActive => {
            GenerationSuccessorCommitOutcome::AlreadyActive
        }
    };
    CommittedGenerationSuccessor::confirmed_streamed(
        exact.successor_id(),
        exact.object_key(),
        exact.metadata_digest(),
        exact.container_digest(),
        exact.container_bytes(),
        outcome,
    )
    .map(Some)
    .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)
}

/// A controlled close still held by the ORIGINAL process may retry the
/// EXACT checkpoint only after a separately accepted current-session DO
/// heartbeat and this affirmative D1 nonapplication response. Unlike a
/// process-restart path this does NOT mint a new lease; the caller MUST
/// separately verify the current coordinator deadline immediately before PUT.
/// False/unknown/changed checkpoint never grants upload, commit or Saved.
#[cfg(any(windows, test))]
pub(crate) fn confirm_retained_exact_retry_nonapplication<T: MachineHttpPort>(
    root: &MaterializationRoot,
    original_lease: &ProfileLease,
    transport: &mut T,
) -> Result<bool, RestartExactLocalCompletionError> {
    let tenant = original_lease.tenant_id();
    let profile = original_lease.profile_id();
    let exact = discover_unresolved_streaming_exact_save_attempt(root, tenant, profile)
        .map_err(|_| RestartExactLocalCompletionError::LocalEvidenceChanged)?
        .ok_or(RestartExactLocalCompletionError::LocalEvidenceChanged)?;
    if !exact.original_lease(original_lease) || !exact.original_device(original_lease) {
        return Err(RestartExactLocalCompletionError::LocalEvidenceChanged);
    }
    Ok(
        request_fresh_retry_decision_streamed(tenant, profile, &exact, original_lease, transport)
            .map_err(RestartExactLocalCompletionError::ControlPlane)?
            == BridgeGenerationSuccessorRetryVerdict::NotAppliedRetryable,
    )
}

/// D1-positive base-only proof for a lone LOCAL_UNSYNCED native close.
#[cfg(any(windows, test))]
fn request_local_unsynced_retry_decision<T: MachineHttpPort>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    base: &GenerationId,
    fresh_lease: &ProfileLease,
    transport: &mut T,
) -> Result<BridgeGenerationSuccessorRetryVerdict, ShippingControlPlaneError> {
    let request = BridgeGenerationLocalUnsyncedRetryDecisionRequest {
        base_generation_id: base.as_str().to_owned(),
        coordinator_session_id: fresh_lease.session_id().as_str().to_owned(),
        coordinator_fencing_token: fresh_lease.fencing_token().as_str().to_owned(),
        coordinator_epoch: fresh_lease.epoch(),
    };
    let response = post_json::<T, core::convert::Infallible, _>(
        transport,
        &successor_path(
            BRIDGE_PROFILE_GENERATION_LOCAL_UNSYNCED_RETRY_DECISION_PATH_TEMPLATE,
            tenant_id,
            profile_id,
        ),
        &request,
    )
    .map_err(|error| match error {
        GenerationSuccessorControlError::ControlPlane(reason) => reason,
        GenerationSuccessorControlError::WriteAdmission(never) => match never {},
    })?;
    if response.len() > MAX_OBSERVE_RESPONSE_BYTES {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    let result =
        serde_json::from_slice::<BridgeGenerationSuccessorRetryDecisionResponse>(&response)
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
    Ok(result.verdict)
}

/// Typed server-positive eligibility for the exact original sealed attempt.
/// Caller has a freshly claimed selected base. No PUT, commit or cleanup.
#[cfg(any(windows, test))]
fn request_fresh_retry_decision<T: MachineHttpPort>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    attempt: &ReadOnlySaveAttempt,
    fresh_lease: &ProfileLease,
    transport: &mut T,
) -> Result<BridgeGenerationSuccessorRetryVerdict, ShippingControlPlaneError> {
    request_fresh_retry_decision_for_descriptor(
        tenant_id,
        profile_id,
        BridgeGenerationSuccessorObserveRequest {
            base_generation_id: attempt.base_generation_id().to_owned(),
            generation_id: attempt.successor_id().to_owned(),
            object_key: attempt.object_key().to_owned(),
            metadata_digest: attempt.metadata_digest().to_owned(),
            container_digest: attempt.container_digest().to_owned(),
            container_bytes: attempt.container_bytes(),
        },
        fresh_lease,
        transport,
    )
}

#[cfg(any(windows, test))]
fn request_fresh_retry_decision_streamed<T: MachineHttpPort>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    attempt: &ReadOnlyStreamedSaveAttempt,
    fresh_lease: &ProfileLease,
    transport: &mut T,
) -> Result<BridgeGenerationSuccessorRetryVerdict, ShippingControlPlaneError> {
    request_fresh_retry_decision_for_descriptor(
        tenant_id,
        profile_id,
        BridgeGenerationSuccessorObserveRequest {
            base_generation_id: attempt.base_generation_id().to_owned(),
            generation_id: attempt.successor_id().to_owned(),
            object_key: attempt.object_key().to_owned(),
            metadata_digest: attempt.metadata_digest().to_owned(),
            container_digest: attempt.container_digest().to_owned(),
            container_bytes: attempt.container_bytes(),
        },
        fresh_lease,
        transport,
    )
}

/// A Prepared CURRENT successor with an interrupted PUT cannot be replayed
/// from the vanished upload spool. Ask the existing D1 observer for an exact
/// nonapplication decision under a freshly acquired Coordinator lease.
/// No cloud mutation, upload, Save receipt, or local byte cleanup occurs here.
#[cfg(windows)]
pub(crate) fn request_prepared_pending_retry_decision<T: MachineHttpPort>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    base: &GenerationId,
    pending: &crate::local_profile::PendingSyncDescriptor,
    fresh_lease: &ProfileLease,
    transport: &mut T,
) -> Result<BridgeGenerationSuccessorRetryVerdict, ShippingControlPlaneError> {
    let descriptor = BridgeGenerationSuccessorObserveRequest {
        base_generation_id: base.as_str().to_owned(),
        generation_id: pending.candidate_generation_id().as_str().to_owned(),
        object_key: encrypted_generation_domain::canonical_generation_object_key(
            tenant_id,
            profile_id,
            pending.candidate_generation_id(),
        ),
        metadata_digest: pending
            .metadata_digest()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        container_digest: pending
            .container_digest()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        container_bytes: pending.container_bytes(),
    };
    request_fresh_retry_decision_for_descriptor(
        tenant_id,
        profile_id,
        descriptor,
        fresh_lease,
        transport,
    )
}
#[cfg(any(windows, test))]
fn request_fresh_retry_decision_for_descriptor<T: MachineHttpPort>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    attempt: BridgeGenerationSuccessorObserveRequest,
    fresh_lease: &ProfileLease,
    transport: &mut T,
) -> Result<BridgeGenerationSuccessorRetryVerdict, ShippingControlPlaneError> {
    let request = BridgeGenerationSuccessorRetryDecisionRequest {
        attempt,
        coordinator_session_id: fresh_lease.session_id().as_str().to_owned(),
        coordinator_fencing_token: fresh_lease.fencing_token().as_str().to_owned(),
        coordinator_epoch: fresh_lease.epoch(),
    };
    let response = post_json::<T, core::convert::Infallible, _>(
        transport,
        &successor_path(
            BRIDGE_PROFILE_GENERATION_RETRY_DECISION_PATH_TEMPLATE,
            tenant_id,
            profile_id,
        ),
        &request,
    )
    .map_err(|error| match error {
        GenerationSuccessorControlError::ControlPlane(reason) => reason,
        GenerationSuccessorControlError::WriteAdmission(never) => match never {},
    })?;
    if response.len() > MAX_OBSERVE_RESPONSE_BYTES {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    let result =
        serde_json::from_slice::<BridgeGenerationSuccessorRetryDecisionResponse>(&response)
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
    Ok(result.verdict)
}

/// Read-only server probe from crash checkpoint after a lost response.
/// Requires fresh machine CNG authentication via the transport. Never submits
/// the old fence, mutates the Profile, or grants permission to repeat PUT.
#[cfg(test)]
pub fn observe_retained_successor_after_restart<T: MachineHttpPort>(
    root: &MaterializationRoot,
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    successor_id: &GenerationId,
    transport: &mut T,
) -> Result<bool, ShippingControlPlaneError> {
    let attempt = crate::shipping_save_attempt::inspect_streaming_exact_save_attempt(
        root,
        tenant_id,
        profile_id,
        successor_id,
    )
    .map_err(|_| ShippingControlPlaneError::InvalidResponse)?
    .ok_or(ShippingControlPlaneError::InvalidResponse)?;
    observe_verified_streamed_attempt(tenant_id, profile_id, &attempt, transport)
}

/// One existing read-only control-plane observation, over *already validated*
/// exact local attempt evidence. Neither the discovered path nor the explicit
/// generation-ID entrypoint rereads/duplicates the full sealed record.
#[cfg(any(windows, test))]
fn observe_verified_exact_attempt<T: MachineHttpPort>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    attempt: &ReadOnlySaveAttempt,
    transport: &mut T,
) -> Result<bool, ShippingControlPlaneError> {
    let request = BridgeGenerationSuccessorObserveRequest {
        base_generation_id: attempt.base_generation_id().to_owned(),
        generation_id: attempt.successor_id().to_owned(),
        object_key: attempt.object_key().to_owned(),
        metadata_digest: attempt.metadata_digest().to_owned(),
        container_digest: attempt.container_digest().to_owned(),
        container_bytes: attempt.container_bytes(),
    };
    observe_exact_descriptor(tenant_id, profile_id, &request, transport)
}

/// The same typed observer accepts a verified file-backed BPAT descriptor:
/// no generation-sized ciphertext allocation and no cloud write authority.
#[cfg(any(windows, test))]
fn observe_verified_streamed_attempt<T: MachineHttpPort>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    attempt: &ReadOnlyStreamedSaveAttempt,
    transport: &mut T,
) -> Result<bool, ShippingControlPlaneError> {
    let request = BridgeGenerationSuccessorObserveRequest {
        base_generation_id: attempt.base_generation_id().to_owned(),
        generation_id: attempt.successor_id().to_owned(),
        object_key: attempt.object_key().to_owned(),
        metadata_digest: attempt.metadata_digest().to_owned(),
        container_digest: attempt.container_digest().to_owned(),
        container_bytes: attempt.container_bytes(),
    };
    observe_exact_descriptor(tenant_id, profile_id, &request, transport)
}

/// Prove that the server-selected CURRENT is the exact direct successor of
/// this local base on the currently authenticated actor/device. The returned
/// version is a D1 fact, not a client-supplied write authority.
#[cfg(any(windows, test))]
pub(crate) fn observe_current_successor_profile_version<T: MachineHttpPort>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    base_generation_id: &GenerationId,
    current: &GenerationDownloadCapability,
    transport: &mut T,
) -> Result<Option<u64>, ShippingControlPlaneError> {
    let metadata_digest = current.metadata_digest();
    let container_digest = current.container_digest();
    let request = BridgeGenerationSuccessorObserveRequest {
        base_generation_id: base_generation_id.as_str().to_owned(),
        generation_id: current.generation_id().as_str().to_owned(),
        object_key: current.object_key().to_owned(),
        metadata_digest: lower_hex_stream(&metadata_digest),
        container_digest: lower_hex_stream(&container_digest),
        container_bytes: current.container_bytes(),
    };
    let observed = observe_exact_descriptor_response(tenant_id, profile_id, &request, transport)?;
    match (observed.active_exact, observed.expected_profile_version) {
        (true, Some(version)) if version > 0 => Ok(Some(version)),
        (false, None) => Ok(None),
        _ => Err(ShippingControlPlaneError::InvalidResponse),
    }
}

/// One exact D1 observation. The endpoint checks the current actor/device,
/// direct base->successor journal, immutable object descriptor and VERIFIED
/// active CURRENT pointer. It never grants upload or commit authority.
#[cfg(any(windows, test))]
fn observe_exact_descriptor_response<T: MachineHttpPort>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    request: &BridgeGenerationSuccessorObserveRequest,
    transport: &mut T,
) -> Result<BridgeGenerationSuccessorObserveResponse, ShippingControlPlaneError> {
    let response = post_json::<T, core::convert::Infallible, _>(
        transport,
        &successor_path(
            BRIDGE_PROFILE_GENERATION_OBSERVE_PATH_TEMPLATE,
            tenant_id,
            profile_id,
        ),
        request,
    )
    .map_err(|error| match error {
        GenerationSuccessorControlError::ControlPlane(reason) => reason,
        GenerationSuccessorControlError::WriteAdmission(never) => match never {},
    })?;
    if response.len() > MAX_OBSERVE_RESPONSE_BYTES {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    serde_json::from_slice::<BridgeGenerationSuccessorObserveResponse>(&response)
        .map_err(|_| ShippingControlPlaneError::InvalidResponse)
}

#[cfg(any(windows, test))]
fn observe_exact_descriptor<T: MachineHttpPort>(
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    request: &BridgeGenerationSuccessorObserveRequest,
    transport: &mut T,
) -> Result<bool, ShippingControlPlaneError> {
    Ok(observe_exact_descriptor_response(tenant_id, profile_id, request, transport)?.active_exact)
}

#[cfg(any(test, feature = "synthetic-test-bin"))]
fn successor_request<S>(
    base_generation_id: &GenerationId,
    prepared: &PreparedDirtyGeneration,
    lease: &ProfileLease,
) -> Result<BridgeProfileGenerationSuccessorRequest, GenerationSuccessorControlError<S>> {
    let container_bytes = u64::try_from(prepared.sealed().container().len())
        .map_err(|_| control_error(ShippingControlPlaneError::InvalidResponse))?;
    Ok(BridgeProfileGenerationSuccessorRequest::new(
        base_generation_id.as_str(),
        prepared.sealed().metadata().generation_id().as_str(),
        &prepared.object_key(),
        prepared.metadata_digest(),
        prepared.container_digest(),
        container_bytes,
        lease.session_id().as_str(),
        lease.fencing_token().as_str(),
        lease.epoch(),
    ))
}

/// Only fixed route names appear in support logs; never print a tenant,
/// profile, token, capability URL, R2 key, or untrusted HTTP response body.
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
fn save_control_operation(path: &str) -> &'static str {
    if path.ends_with("/generation-successor/upload-capability") {
        "UPLOAD_CAPABILITY"
    } else if path.ends_with("/generation-successor/commit") {
        "COMMIT"
    } else if path.ends_with("/generation-successor/local-unsynced/retry-decision") {
        "LOCAL_UNSYNCED_RETRY_DECISION"
    } else if path.ends_with("/generation-successor/retry-decision") {
        "RETRY_DECISION"
    } else {
        "UNCLASSIFIED"
    }
}

/// The full RFC7807 payload is untrusted and may contain sensitive material.
/// Reuse the existing bounded/allowlisted machine decoder, bound to the
/// correlation issued for this exact request. Logs are evidence only and
/// never change authorization, retry, or reconciliation decisions.
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
fn report_save_control_refusal(
    path: &str,
    correlation_id: &CorrelationId,
    response: &MachineHttpResponse,
) {
    let problem = safe_machine_problem_code(response, correlation_id).unwrap_or("unclassified");
    eprintln!(
        "BRIDGE_SAVE_CONTROL_HTTP={};HTTP_STATUS={};PROBLEM_CODE={};CORRELATION={};NEXT_SAFE_STEP=PRESERVE_LOCAL_BYTES",
        save_control_operation(path),
        response.status(),
        problem,
        correlation_id.as_str()
    );
}

#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
fn post_json<T, S, B>(
    transport: &mut T,
    path: &str,
    body: &B,
) -> Result<Vec<u8>, GenerationSuccessorControlError<S>>
where
    T: MachineHttpPort,
    B: serde::Serialize,
{
    let correlation_id = next_correlation_id()?;
    let mut encoded = serde_json::to_vec(body)
        .map_err(|_| control_error(ShippingControlPlaneError::InvalidResponse))?;
    let response = transport
        .request(
            MachineHttpMethod::PostJson,
            path,
            &correlation_id,
            Some(&encoded),
        )
        .map_err(|_| control_error(ShippingControlPlaneError::Transport));
    encoded.fill(0);
    let response = response?;
    if !(200..300).contains(&response.status()) {
        report_save_control_refusal(path, &correlation_id, &response);
    }
    if matches!(response.status(), 408 | 429) || (500..=599).contains(&response.status()) {
        // Commit or capability effects may be ambiguous. Preserve exact
        // persisted attempt identity; never treat this as authority to retry
        // an upload/commit or to label the browser profile Saved.
        return Err(control_error(
            ShippingControlPlaneError::HttpServerUncertain,
        ));
    }
    if !(200..300).contains(&response.status()) {
        return Err(control_error(ShippingControlPlaneError::HttpStatus));
    }
    Ok(response.body().to_vec())
}

pub(crate) fn decode_upload_authorization<S>(
    decoded: BridgeGenerationUploadCapabilityResponse,
) -> Result<GenerationUploadAuthorization, GenerationSuccessorControlError<S>> {
    match decoded.state.as_str() {
        "verified"
            if decoded.method.is_none()
                && decoded.url.is_none()
                && decoded.headers.is_empty()
                && decoded.expires_seconds.is_none() =>
        {
            Ok(GenerationUploadAuthorization::Verified)
        }
        "uploadRequired" => {
            let method = decoded
                .method
                .ok_or_else(|| control_error(ShippingControlPlaneError::InvalidResponse))?;
            let url = decoded
                .url
                .ok_or_else(|| control_error(ShippingControlPlaneError::InvalidResponse))?;
            let expires_seconds = decoded
                .expires_seconds
                .ok_or_else(|| control_error(ShippingControlPlaneError::InvalidResponse))?;
            if method != "PUT"
                || !valid_signed_upload_url(&url)
                || !(1..=MAX_UPLOAD_CAPABILITY_EXPIRES_SECONDS).contains(&expires_seconds)
                || decoded.headers.is_empty()
                || decoded.headers.len() > MAX_SIGNED_UPLOAD_HEADERS
            {
                return Err(control_error(ShippingControlPlaneError::InvalidResponse));
            }
            let mut headers = Vec::with_capacity(decoded.headers.len());
            for header in decoded.headers {
                if !valid_header_name(&header.name) || !valid_header_value(&header.value) {
                    return Err(control_error(ShippingControlPlaneError::InvalidResponse));
                }
                headers.push((header.name, header.value));
            }
            Ok(GenerationUploadAuthorization::UploadRequired(
                SignedGenerationUploadCapability::new(url, headers, expires_seconds),
            ))
        }
        _ => Err(control_error(ShippingControlPlaneError::InvalidResponse)),
    }
}

fn valid_signed_upload_url(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    !rest.is_empty()
        && value.len() <= MAX_SIGNED_UPLOAD_URL_BYTES
        && !value.contains('#')
        && !value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
}

fn valid_header_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_SIGNED_UPLOAD_HEADER_NAME_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_header_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_SIGNED_UPLOAD_HEADER_VALUE_BYTES
        && !value
            .bytes()
            .any(|byte| byte == b'\r' || byte == b'\n' || byte == 0)
}

#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
fn successor_path(template: &str, tenant_id: &TenantId, profile_id: &ProfileId) -> String {
    template
        .replace("{tenantId}", tenant_id.as_str())
        .replace("{profileId}", profile_id.as_str())
}

#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
fn next_correlation_id<S>() -> Result<CorrelationId, GenerationSuccessorControlError<S>> {
    let sequence = SAVE_REQUEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    CorrelationId::parse(format!("corr_p3_generation_save_{sequence:020}"))
        .map_err(|_| control_error(ShippingControlPlaneError::Clock))
}

const fn control_error<S>(error: ShippingControlPlaneError) -> GenerationSuccessorControlError<S> {
    GenerationSuccessorControlError::ControlPlane(error)
}

#[cfg(test)]
mod tests {
    use super::{
        ControlPlaneGenerationSuccessor, GenerationSuccessorControlError,
        RestartExactCommitObservation, RestartExactLocalCompletion,
        RestartExactLocalCompletionError, complete_active_exact_after_restart,
        observe_discovered_successor_after_restart, observe_retained_successor_after_restart,
    };
    use crate::browser_execution::load_materialization_binding;
    use crate::dirty_generation::{
        GenerationWriteAdmission, GenerationWriteAdmissionPort, prepare_dirty_generation_candidate,
    };
    use crate::local_profile::{BridgeWorkspaceLock, LocalGenerationRecord, MaterializationRoot};
    use crate::shipping_control_plane::{
        MachineHttpMethod, MachineHttpPort, MachineHttpResponse, ShippingControlPlaneError,
    };
    use crate::shipping_generation_save::{
        GenerationSuccessorCommitOutcome, GenerationSuccessorControlPort,
        GenerationUploadAuthorization,
    };
    use crate::shipping_save_attempt::{
        discover_unresolved_exact_save_attempt, discover_unresolved_streaming_exact_save_attempt,
        has_unresolved_save_attempt_for_profile, inspect_exact_save_attempt,
        persist_exact_save_attempt, persist_local_unsynced_intent,
        retire_local_unsynced_after_exact_checkpoint,
    };
    use bridge_domain::BridgePortError;
    use profile_platform_primitives::{
        CorrelationId, DeviceId, FencingToken, GenerationId, ProfileId, SessionId, TenantId,
        UnixMillis,
    };
    use session_domain::ProfileLease;
    #[cfg(windows)]
    use sha2::{Digest, Sha256};
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU64, Ordering};

    static FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

    #[test]
    fn first_seal_recovery_does_not_call_oversize_corruption_or_grant_retry() {
        use super::first_seal_recovery_failure;
        use crate::shipping_save_attempt::SaveAttemptEvidenceError as Evidence;
        use RestartExactLocalCompletionError as Failure;
        for (source, expected) in [
            (Evidence::SnapshotTooLarge, Failure::NativeSnapshotTooLarge),
            (Evidence::WriteAdmissionTransport, Failure::PreSealTransport),
            (
                Evidence::WriteAdmissionResponseUncertain,
                Failure::PreSealResponseUncertain,
            ),
            (Evidence::WriteAdmissionRejected, Failure::PreSealRejected),
            (
                Evidence::WriteAdmissionUnavailable,
                Failure::PreSealUnavailable,
            ),
            (Evidence::Changed, Failure::LocalEvidenceChanged),
        ] {
            assert_eq!(first_seal_recovery_failure(source), expected);
        }
    }

    #[test]
    fn current_successor_observation_returns_only_the_d1_verified_base_version()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::observe_current_successor_profile_version;
        use crate::generation_reopen::GenerationDownloadCapability;

        let tenant = TenantId::parse("tenant_current_observe_01")?;
        let profile = ProfileId::parse("profile_current_observe_01")?;
        let base = GenerationId::parse("generation_current_observe_base")?;
        let successor = GenerationId::parse("generation_current_observe_next")?;
        let current = GenerationDownloadCapability::new(
            successor.clone(),
            format!(
                "tenants/{}/profiles/{}/generations/{}.bpgc",
                tenant.as_str(),
                profile.as_str(),
                successor.as_str(),
            ),
            [0x11; 32],
            [0x22; 32],
            4_096,
            "https://objects.example.invalid/signed-read-only".to_owned(),
            60,
        );
        let mut exact = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":true,"expectedProfileVersion":11}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            observe_current_successor_profile_version(
                &tenant, &profile, &base, &current, &mut exact,
            )?,
            Some(11)
        );
        assert_eq!(exact.paths.len(), 1);
        assert!(exact.paths[0].ends_with("/generation-successor/observe"));

        let mut foreign_or_stale = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":false}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            observe_current_successor_profile_version(
                &tenant,
                &profile,
                &base,
                &current,
                &mut foreign_or_stale,
            )?,
            None
        );

        let mut malformed = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":true}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            observe_current_successor_profile_version(
                &tenant,
                &profile,
                &base,
                &current,
                &mut malformed,
            ),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        Ok(())
    }

    #[test]
    fn save_http_diagnostics_never_include_tenant_profile_or_untrusted_route() {
        use super::save_control_operation;
        let base = "/bridge/v1/tenants/private_tenant/profiles/private_profile";
        for (suffix, expected) in [
            (
                "/generation-successor/upload-capability",
                "UPLOAD_CAPABILITY",
            ),
            ("/generation-successor/commit", "COMMIT"),
            ("/generation-successor/retry-decision", "RETRY_DECISION"),
            (
                "/generation-successor/local-unsynced/retry-decision",
                "LOCAL_UNSYNCED_RETRY_DECISION",
            ),
            ("/generation-successor/unrecognized", "UNCLASSIFIED"),
        ] {
            let label = save_control_operation(&format!("{base}{suffix}"));
            assert_eq!(label, expected);
            assert!(!label.contains("private"));
            assert!(!label.contains('/'));
        }
    }

    #[derive(Default)]
    struct Transport {
        responses: VecDeque<MachineHttpResponse>,
        paths: Vec<String>,
    }

    impl MachineHttpPort for Transport {
        type Error = BridgePortError;

        fn request(
            &mut self,
            method: MachineHttpMethod,
            path: &str,
            _correlation_id: &CorrelationId,
            body: Option<&[u8]>,
        ) -> Result<MachineHttpResponse, Self::Error> {
            if method != MachineHttpMethod::PostJson || body.is_none() {
                return Err(BridgePortError::InvalidResponse);
            }
            self.paths.push(path.to_owned());
            self.responses
                .pop_front()
                .ok_or(BridgePortError::Unavailable)
        }
    }

    /// Exercise the shipping streaming publisher, not the historical restart
    /// helper. Only the Commit reply is lost; authorization and Observe still
    /// use the ordinary typed machine port.
    #[cfg(windows)]
    struct CommitAckLost {
        inner: Transport,
        commit_count: usize,
        commit_body: Option<serde_json::Value>,
        observe_body: Option<serde_json::Value>,
    }

    #[cfg(windows)]
    impl MachineHttpPort for CommitAckLost {
        type Error = BridgePortError;

        fn request(
            &mut self,
            method: MachineHttpMethod,
            path: &str,
            correlation_id: &CorrelationId,
            body: Option<&[u8]>,
        ) -> Result<MachineHttpResponse, Self::Error> {
            if path.ends_with("/generation-successor/commit") {
                assert_eq!(method, MachineHttpMethod::PostJson);
                self.commit_body = Some(
                    serde_json::from_slice(body.expect("Commit JSON")).expect("valid Commit JSON"),
                );
                self.commit_count += 1;
                self.inner.paths.push(path.to_owned());
                return Err(BridgePortError::Unavailable);
            }
            if path.ends_with("/generation-successor/observe") {
                self.observe_body = Some(
                    serde_json::from_slice(body.expect("Observe JSON"))
                        .expect("valid Observe JSON"),
                );
            }
            self.inner.request(method, path, correlation_id, body)
        }
    }

    #[cfg(windows)]
    #[test]
    fn shipping_streamed_commit_lost_ack_requires_exact_active_observation_without_retry()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::generation_snapshot::{
            digest_closed_workspace_streaming, seal_closed_workspace_streaming,
        };

        for active_exact in [true, false] {
            let fixture = Fixture::new()?;
            let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
            let workspace =
                root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
            // The positive case crosses the former 64 MiB ceiling with fully
            // written, non-sparse opaque WAL-shaped working bytes. This proves
            // streaming preservation, not a Firefox-valid SQLite WAL; that
            // separate property requires the ignored native staging fixture.
            let original_wal = if active_exact {
                Some(write_non_sparse_wal_fixture(
                    &workspace.path().join("user_data/cookies.sqlite-wal"),
                )?)
            } else {
                None
            };
            let candidate = fixture
                .prepared
                .candidate_workspace()
                .generation_id()
                .clone();
            let inventory = workspace.inventory()?;
            let (plain_bytes, plain_digest) =
                digest_closed_workspace_streaming(&workspace, &inventory)?;
            if active_exact {
                assert!(plain_bytes > 65 * 1024 * 1024);
            }
            let mut sealer = Sealer;
            let material = sealer.admit_write(
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &candidate,
                plain_digest,
            )?;
            let encrypted = seal_closed_workspace_streaming(
                &workspace,
                &inventory,
                &candidate,
                Some(&fixture.base),
                material,
                plain_bytes,
                plain_digest,
            )?;
            let mut network = CommitAckLost {
                inner: Transport {
                    responses: VecDeque::from([
                        MachineHttpResponse::new(
                            200,
                            br#"{"state":"uploadRequired","method":"PUT","url":"https://r2.example.test/exact","headers":[{"name":"x-amz-date","value":"20261026T000000Z"}],"expiresSeconds":120}"#.to_vec(),
                        ),
                        MachineHttpResponse::new(
                            200,
                            br#"{"state":"verified","method":null,"url":null,"headers":[],"expiresSeconds":null}"#.to_vec(),
                        ),
                        MachineHttpResponse::new(
                            200,
                            format!("{{\"activeExact\":{active_exact}}}").into_bytes(),
                        ),
                    ]),
                    paths: Vec::new(),
                },
                commit_count: 0,
                commit_body: None,
                observe_body: None,
            };
            let mut upload = HashingStreamPut::default();
            let coordinator =
                crate::shipping_control_plane::SharedControlPlaneCoordinator::test_with_lease(
                    Transport {
                        responses: VecDeque::new(),
                        paths: Vec::new(),
                    },
                    &fixture.lease,
                );
            let result = super::publish_closed_streamed_successor(
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &candidate,
                &encrypted,
                &fixture.lease,
                &coordinator,
                &mut network,
                &mut upload,
            );
            assert_eq!(
                result,
                if active_exact {
                    Ok(())
                } else {
                    Err(ShippingControlPlaneError::HttpServerUncertain)
                },
                "ambiguous Commit can complete only on exact ACTIVE_EXACT"
            );
            assert_eq!(upload.calls, 1, "no second signed PUT after lost ACK");
            assert_eq!(upload.bytes, encrypted.container_bytes());
            assert_eq!(upload.digest, Some(encrypted.container_digest()));
            assert_eq!(network.commit_count, 1, "no second Commit after lost ACK");
            let committed = network
                .commit_body
                .as_ref()
                .ok_or("Commit was not attempted")?;
            let observed = network.observe_body.as_ref().ok_or("no exact Observe")?;
            for field in [
                "baseGenerationId",
                "generationId",
                "objectKey",
                "metadataDigest",
                "containerDigest",
                "containerBytes",
            ] {
                assert!(committed.get(field).is_some(), "Commit omitted {field}");
                assert_eq!(
                    committed.get(field),
                    observed.get(field),
                    "Observe changed {field}"
                );
            }
            assert_eq!(committed["baseGenerationId"], fixture.base.as_str());
            assert_eq!(committed["generationId"], candidate.as_str());
            for lease_field in [
                "coordinatorSessionId",
                "coordinatorFencingToken",
                "coordinatorEpoch",
            ] {
                assert!(
                    observed.get(lease_field).is_none(),
                    "Observe must be read-only"
                );
            }
            assert_eq!(network.inner.paths.len(), 4);
            for (path, suffix) in network.inner.paths.iter().zip([
                "/generation-successor/upload-capability",
                "/generation-successor/upload-capability",
                "/generation-successor/commit",
                "/generation-successor/observe",
            ]) {
                assert!(path.ends_with(suffix), "unexpected machine route");
                assert!(path.contains(fixture.tenant.as_str()));
                assert!(path.contains(fixture.profile.as_str()));
            }
            assert!(network.inner.responses.is_empty());
            if let Some(expected_digest) = original_wal {
                let wal = workspace.path().join("user_data/cookies.sqlite-wal");
                assert_eq!(std::fs::metadata(&wal)?.len(), 65 * 1024 * 1024);
                assert_eq!(stream_file_sha256(&wal)?, expected_digest);
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    fn write_non_sparse_wal_fixture(
        path: &std::path::Path,
    ) -> Result<[u8; 32], Box<dyn std::error::Error>> {
        use std::io::Write;

        std::fs::create_dir_all(path.parent().ok_or("WAL parent missing")?)?;
        let mut file = std::fs::File::create(path)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0x5a_u8; 65_536];
        for (index, byte) in buffer.iter_mut().enumerate() {
            *byte = (index % 251) as u8 + 1;
        }
        // 1,040 complete writes, not File::set_len or an in-memory 65 MiB Vec.
        for block in 0_u64..(65 * 16) {
            buffer[..8].copy_from_slice(&block.to_le_bytes());
            file.write_all(&buffer)?;
            hasher.update(&buffer);
        }
        file.sync_all()?;
        assert_eq!(file.metadata()?.len(), 65 * 1024 * 1024);
        Ok(hasher.finalize().into())
    }

    #[cfg(windows)]
    fn stream_file_sha256(path: &std::path::Path) -> Result<[u8; 32], Box<dyn std::error::Error>> {
        use std::io::Read;

        let mut file = std::fs::File::open(path)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 65_536];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        Ok(hasher.finalize().into())
    }

    /// The production publisher accepts a streaming port: tests must not
    /// accidentally hide a full 65 MiB allocation inside their fake PUT.
    #[cfg(windows)]
    #[derive(Default)]
    struct HashingStreamPut {
        calls: usize,
        bytes: u64,
        digest: Option<[u8; 32]>,
    }

    #[cfg(windows)]
    impl crate::shipping_generation_save::SignedGenerationObjectPutPort for HashingStreamPut {
        type Error = BridgePortError;

        fn put_exact(
            &mut self,
            _capability: &crate::shipping_generation_save::SignedGenerationUploadCapability,
            _ciphertext: &[u8],
        ) -> Result<(), Self::Error> {
            Err(BridgePortError::InvalidResponse)
        }
    }

    #[cfg(windows)]
    impl crate::shipping_generation_save::SignedGenerationObjectStreamPutPort for HashingStreamPut {
        fn put_verified_stream(
            &mut self,
            _capability: &crate::shipping_generation_save::SignedGenerationUploadCapability,
            object: &mut crate::generation_object_spool::VerifiedGenerationObjectFile,
        ) -> Result<(), Self::Error> {
            use std::io::Read;

            object
                .recheck_and_rewind()
                .map_err(|_| BridgePortError::InvalidResponse)?;
            let mut hasher = Sha256::new();
            let mut buffer = [0_u8; 65_536];
            self.calls += 1;
            self.bytes = 0;
            loop {
                let count = object
                    .reader()
                    .read(&mut buffer)
                    .map_err(|_| BridgePortError::Unavailable)?;
                if count == 0 {
                    break;
                }
                self.bytes = self
                    .bytes
                    .checked_add(count as u64)
                    .ok_or(BridgePortError::InvalidResponse)?;
                hasher.update(&buffer[..count]);
            }
            self.digest = Some(hasher.finalize().into());
            object
                .recheck_and_rewind()
                .map_err(|_| BridgePortError::InvalidResponse)?;
            Ok(())
        }
    }

    #[derive(Default)]
    struct Sealer;

    impl GenerationWriteAdmissionPort for Sealer {
        type Error = BridgePortError;

        fn admit_write(
            &mut self,
            _tenant_id: &TenantId,
            _profile_id: &ProfileId,
            _base_generation_id: &GenerationId,
            _generation_id: &GenerationId,
            _plaintext_digest: [u8; 32],
        ) -> Result<GenerationWriteAdmission, Self::Error> {
            Ok(GenerationWriteAdmission::approved())
        }
    }

    struct Fixture {
        root_path: std::path::PathBuf,
        tenant: TenantId,
        profile: ProfileId,
        base: GenerationId,
        prepared: crate::dirty_generation::PreparedDirtyGeneration,
        lease: ProfileLease,
    }

    impl Fixture {
        fn new() -> Result<Self, Box<dyn std::error::Error>> {
            let sequence = FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let root_path = std::env::temp_dir().join(format!(
                "profile-bridge-successor-control-{}-{sequence}",
                std::process::id()
            ));
            let root = MaterializationRoot::open_or_create(root_path.clone())?;
            let tenant = TenantId::parse(format!("tenant_successor_control_{sequence}"))?;
            let profile = ProfileId::parse(format!("profile_successor_control_{sequence}"))?;
            let base =
                GenerationId::parse(format!("generation_successor_control_base_{sequence}"))?;
            let candidate =
                GenerationId::parse(format!("generation_successor_control_next_{sequence}"))?;
            let device = DeviceId::parse(format!("device_successor_control_{sequence}"))?;
            let workspace = root.create_generation(&tenant, &profile, &base)?;
            std::fs::write(workspace.path().join("prefs.js"), b"save")?;
            let identity = crate::test_support::browser_identity_fixture(
                "camoufox-test-runtime-v1",
                "a".repeat(64),
                "successor-control-profile-stable",
                "b".repeat(64),
            )?;
            crate::browser_execution::persist_browser_identity(&workspace, &identity)?;
            let mut record = LocalGenerationRecord::new(base.clone(), 4, UnixMillis::new(1));
            record.set_locked(true)?;
            record.begin_use(UnixMillis::new(2))?;
            record.graceful_close(UnixMillis::new(3))?;
            let mut sealer = Sealer;
            let prepared = prepare_dirty_generation_candidate(
                &record,
                &workspace,
                &root,
                &tenant,
                &profile,
                &candidate,
                &mut sealer,
            )?;
            let lease = ProfileLease::issue(
                tenant.clone(),
                profile.clone(),
                SessionId::parse(format!("session_successor_control_{sequence}"))?,
                device,
                4,
                FencingToken::parse(format!("fence_successor_control_{sequence}"))?,
            )?;
            Ok(Self {
                root_path,
                tenant,
                profile,
                base,
                prepared,
                lease,
            })
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = crate::test_support::remove_test_root(&self.root_path);
        }
    }

    #[test]
    fn local_unsynced_intent_is_retired_only_after_complete_exact_checkpoint()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
        // Byte-for-byte idempotence requires the identical original scoped
        // lease, inventory and local browser working bytes.
        persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        assert!(
            discover_unresolved_exact_save_attempt(&root, &fixture.tenant, &fixture.profile,)
                .is_err()
        );
        persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
        let checkpoint = inspect_exact_save_attempt(
            &root,
            &fixture.tenant,
            &fixture.profile,
            fixture.prepared.candidate_workspace().generation_id(),
        )?
        .ok_or("missing exact sealed checkpoint")?;
        retire_local_unsynced_after_exact_checkpoint(&root, &source, &fixture.lease, &checkpoint)?;
        // The small intent is gone; the full ciphertext checkpoint is NOT
        // retired, so lost PUT/commit still blocks unsafe future Open.
        let discovered =
            discover_unresolved_exact_save_attempt(&root, &fixture.tenant, &fixture.profile)?
                .ok_or("checkpoint unexpectedly retired")?;
        assert_eq!(discovered.ciphertext(), checkpoint.ciphertext());
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        Ok(())
    }

    #[test]
    fn lone_local_unsynced_is_verified_but_never_grants_cloud_retry()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        let original = std::fs::read(source.path().join("prefs.js"))?;
        persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
        assert!(
            discover_unresolved_exact_save_attempt(&root, &fixture.tenant, &fixture.profile,)
                .is_err()
        );
        let fresh = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_lone_local_unsynced")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_lone_local_unsynced")?,
        )?;
        let mut transport = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        let disposition = complete_active_exact_after_restart(
            &root,
            &fixture.tenant,
            &fixture.profile,
            &fixture.base,
            &fresh,
            &mut transport,
        );
        assert_eq!(
            disposition,
            Ok(RestartExactLocalCompletion::LocalUnsyncedAuthorizedAwaitingFirstSeal),
        );
        assert_eq!(transport.paths.len(), 1);
        assert!(
            transport.paths[0].ends_with("/generation-successor/local-unsynced/retry-decision")
        );
        assert_eq!(std::fs::read(source.path().join("prefs.js"))?, original);
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        // D1 may explicitly refuse the same locally intact source.
        let mut denied = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"verdict":"BLOCKED"}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
                &mut denied,
            ),
            Ok(RestartExactLocalCompletion::RetryDecisionBlocked),
        );
        assert_eq!(denied.paths.len(), 1);
        let foreign_device = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_lone_foreign")?,
            DeviceId::parse("device_lone_foreign")?,
            fresh.epoch() + 1,
            FencingToken::parse("fence_lone_foreign")?,
        )?;
        let mut no_network = Transport::default();
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &foreign_device,
                &mut no_network,
            ),
            Err(RestartExactLocalCompletionError::WriterOrLockUnresolved),
        );
        assert!(no_network.paths.is_empty());
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        // A stale epoch or an unrelated selected base never makes the
        // offline source an authorized fresh writer or allows N+2.
        let mut denied_transport = Transport::default();
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fixture.lease,
                &mut denied_transport,
            ),
            Err(RestartExactLocalCompletionError::WriterOrLockUnresolved),
        );
        assert!(denied_transport.paths.is_empty());
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                fixture.prepared.candidate_workspace().generation_id(),
                &fresh,
                &mut denied_transport,
            ),
            Ok(RestartExactLocalCompletion::ServerSelectedDifferentGeneration),
        );
        assert!(denied_transport.paths.is_empty());
        Ok(())
    }

    #[test]
    fn tampered_lone_local_unsynced_preserves_native_bytes_and_blocks_recovery()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
        std::fs::write(
            source.path().join("prefs.js"),
            b"changed-without-checkpoint",
        )?;
        let fresh = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_lone_tampered")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_lone_tampered")?,
        )?;
        let mut transport = Transport::default();
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
                &mut transport,
            ),
            Err(RestartExactLocalCompletionError::LocalEvidenceChanged),
        );
        assert!(transport.paths.is_empty());
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        assert_eq!(
            std::fs::read(source.path().join("prefs.js"))?,
            b"changed-without-checkpoint",
        );
        Ok(())
    }

    #[test]
    fn crash_with_local_intent_and_exact_checkpoint_resumes_active_exact_without_new_put()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        let original = std::fs::read(source.path().join("prefs.js"))?;
        persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
        persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
        // Simulate process death EXACTLY between checkpoint hardlink and
        // small intent retirement: two valid files belong to one attempt.
        let successor = fixture.prepared.candidate_workspace().generation_id();
        let checkpoint =
            discover_unresolved_exact_save_attempt(&root, &fixture.tenant, &fixture.profile)?
                .ok_or("matching exact pair not discoverable")?;
        assert_eq!(checkpoint.successor_id(), successor.as_str());
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);

        let fresh = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_fresh_crash_pair")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_fresh_crash_pair")?,
        )?;
        let mut transport = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":true}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                successor,
                &fresh,
                &mut transport,
            ),
            Ok(RestartExactLocalCompletion::ActiveExactLocalReady),
        );
        assert_eq!(transport.paths.len(), 1);
        assert!(transport.paths[0].ends_with("/generation-successor/observe"));
        assert!(!has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        assert_eq!(std::fs::read(source.path().join("prefs.js"))?, original);
        let bound = load_materialization_binding(
            fixture.prepared.candidate_workspace(),
            &fixture.tenant,
            &fixture.profile,
            successor,
        )?;
        assert_eq!(
            bound.source_container_sha256(),
            checkpoint.container_digest()
        );
        Ok(())
    }

    #[test]
    fn crash_pair_refuses_foreign_intent_and_pending_stage_before_server_effect()
    -> Result<(), Box<dyn std::error::Error>> {
        for tamper in ["mismatched_intent", "extra_pending"] {
            let fixture = Fixture::new()?;
            let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
            let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
            let bytes_before = std::fs::read(source.path().join("prefs.js"))?;
            persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
            persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
            let marker = std::fs::read_dir(root.path())?
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .find(|path| {
                    path.file_name().is_some_and(|name| {
                        name.to_string_lossy()
                            .ends_with("-local-unsynced-v1.intent")
                    })
                })
                .ok_or("missing durable local intent")?;
            if tamper == "mismatched_intent" {
                let mut value: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&marker)?)?;
                value["epoch"] = serde_json::json!(fixture.lease.epoch() + 5);
                std::fs::write(&marker, serde_json::to_vec(&value)?)?;
            } else {
                let extra = root.path().join(format!(
                    "{}.pending-foreign",
                    marker
                        .file_name()
                        .ok_or("intent filename")?
                        .to_string_lossy()
                        .trim_end_matches("-local-unsynced-v1.intent")
                ));
                std::fs::write(extra, b"unexpected-third-save-evidence")?;
            }
            assert!(
                discover_unresolved_exact_save_attempt(&root, &fixture.tenant, &fixture.profile,)
                    .is_err()
            );
            let fresh = ProfileLease::issue(
                fixture.tenant.clone(),
                fixture.profile.clone(),
                SessionId::parse("session_crash_negative")?,
                fixture.lease.device_id().clone(),
                fixture.lease.epoch() + 1,
                FencingToken::parse("fence_crash_negative")?,
            )?;
            let mut network = Transport::default();
            assert_eq!(
                complete_active_exact_after_restart(
                    &root,
                    &fixture.tenant,
                    &fixture.profile,
                    fixture.prepared.candidate_workspace().generation_id(),
                    &fresh,
                    &mut network,
                ),
                Err(RestartExactLocalCompletionError::LocalEvidenceChanged),
            );
            assert!(network.paths.is_empty());
            assert!(has_unresolved_save_attempt_for_profile(
                &root,
                &fixture.tenant,
                &fixture.profile,
            )?);
            assert_eq!(std::fs::read(source.path().join("prefs.js"))?, bytes_before);
        }
        Ok(())
    }

    #[test]
    fn changed_source_cannot_retire_local_unsynced_intent() -> Result<(), Box<dyn std::error::Error>>
    {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
        persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
        let checkpoint = inspect_exact_save_attempt(
            &root,
            &fixture.tenant,
            &fixture.profile,
            fixture.prepared.candidate_workspace().generation_id(),
        )?
        .ok_or("missing checkpoint")?;
        std::fs::write(source.path().join("prefs.js"), b"modified-after-close")?;
        assert!(
            retire_local_unsynced_after_exact_checkpoint(
                &root,
                &source,
                &fixture.lease,
                &checkpoint,
            )
            .is_err()
        );
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        assert_eq!(
            std::fs::read(source.path().join("prefs.js"))?,
            b"modified-after-close",
        );
        Ok(())
    }

    #[test]
    fn verified_upload_response_and_commit_are_strictly_typed()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let transport = Transport {
            responses: VecDeque::from([
                MachineHttpResponse::new(
                    200,
                    br#"{"state":"verified","method":null,"url":null,"headers":[],"expiresSeconds":null}"#
                        .to_vec(),
                ),
                MachineHttpResponse::new(200, br#"{"outcome":"ACTIVATED"}"#.to_vec()),
            ]),
            paths: Vec::new(),
        };
        let mut sealer = Sealer;
        let mut client = ControlPlaneGenerationSuccessor::new(transport, &mut sealer);
        assert_eq!(
            client.upload_authorization(
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fixture.prepared,
                &fixture.lease,
            )?,
            GenerationUploadAuthorization::Verified
        );
        assert_eq!(
            client.commit_successor(
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fixture.prepared,
                &fixture.lease,
            )?,
            GenerationSuccessorCommitOutcome::Activated
        );
        Ok(())
    }

    #[test]
    fn restarted_active_exact_repairs_binding_and_retires_only_completed_checkpoint()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
        let successor = fixture.prepared.candidate_workspace().generation_id();
        // Windows/Bridge crash leaves a persistent old device marker but no
        // live root admission. Recovery must prove fresh epoch and same writer.
        let old = BridgeWorkspaceLock::acquire(
            &source,
            fixture.lease.device_id(),
            fixture.lease.epoch(),
        )?;
        drop(old);
        let new_lease = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_fresh_local_recovery")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_fresh_local_recovery")?,
        )?;
        let mut transport = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":true}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                successor,
                &new_lease,
                &mut transport,
            ),
            Ok(RestartExactLocalCompletion::ActiveExactLocalReady),
        );
        assert_eq!(transport.paths.len(), 1);
        assert!(transport.paths[0].ends_with("/generation-successor/observe"));
        let bound = load_materialization_binding(
            fixture.prepared.candidate_workspace(),
            &fixture.tenant,
            &fixture.profile,
            successor,
        )?;
        assert_eq!(
            bound.source_container_sha256(),
            fixture.prepared.container_digest(),
        );
        assert!(!has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        assert!(!source.path().join(".profile-platform.lock").exists());
        assert_eq!(std::fs::read(source.path().join("prefs.js"))?, b"save");
        assert_eq!(
            std::fs::read(
                fixture
                    .prepared
                    .candidate_workspace()
                    .path()
                    .join("prefs.js")
            )?,
            b"save",
        );
        let mut no_network = Transport::default();
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                successor,
                &new_lease,
                &mut no_network,
            ),
            Ok(RestartExactLocalCompletion::NoCanonicalCheckpoint),
        );
        assert!(no_network.paths.is_empty());
        Ok(())
    }

    #[test]
    fn restarted_local_completion_refuses_not_active_foreign_and_tampered_bytes()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
        let successor = fixture.prepared.candidate_workspace().generation_id();
        let fresh = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_fresh_negative_recovery")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_fresh_negative_recovery")?,
        )?;
        let original = std::fs::read(source.path().join("prefs.js"))?;
        let mut blocked = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"verdict":"BLOCKED"}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
                &mut blocked,
            ),
            Ok(RestartExactLocalCompletion::RetryDecisionBlocked),
        );
        assert_eq!(blocked.paths.len(), 1);
        assert!(blocked.paths[0].ends_with("/generation-successor/retry-decision"));
        let mut permitted = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
                &mut permitted,
            ),
            Ok(RestartExactLocalCompletion::RetryDecisionConfirmedAwaitingResumption),
        );
        assert_eq!(permitted.paths.len(), 1);
        assert!(permitted.paths[0].ends_with("/generation-successor/retry-decision"));
        assert_eq!(std::fs::read(source.path().join("prefs.js"))?, original);
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        let mut stale = Transport::default();
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fixture.lease,
                &mut stale,
            ),
            Err(RestartExactLocalCompletionError::WriterOrLockUnresolved),
        );
        assert!(stale.paths.is_empty());
        let mut not_active = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":false}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                successor,
                &fresh,
                &mut not_active,
            ),
            Ok(RestartExactLocalCompletion::NotActiveExact),
        );
        assert_eq!(not_active.paths.len(), 1);
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        assert!(
            load_materialization_binding(
                fixture.prepared.candidate_workspace(),
                &fixture.tenant,
                &fixture.profile,
                successor,
            )
            .is_err()
        );

        std::fs::write(
            fixture
                .prepared
                .candidate_workspace()
                .path()
                .join("prefs.js"),
            b"mutated-browser-after-seal",
        )?;
        let mut must_not_observe = Transport::default();
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                successor,
                &fresh,
                &mut must_not_observe,
            ),
            Err(RestartExactLocalCompletionError::LocalEvidenceChanged),
        );
        assert!(must_not_observe.paths.is_empty());
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        Ok(())
    }

    #[derive(Default)]
    struct RecoveryPut {
        calls: usize,
        exact_bytes: Vec<u8>,
    }

    impl crate::shipping_generation_save::SignedGenerationObjectPutPort for RecoveryPut {
        type Error = BridgePortError;

        fn put_exact(
            &mut self,
            _capability: &crate::shipping_generation_save::SignedGenerationUploadCapability,
            ciphertext: &[u8],
        ) -> Result<(), Self::Error> {
            self.calls += 1;
            self.exact_bytes = ciphertext.to_vec();
            Ok(())
        }
    }

    impl crate::shipping_generation_save::SignedGenerationObjectStreamPutPort for RecoveryPut {
        fn put_verified_stream(
            &mut self,
            _capability: &crate::shipping_generation_save::SignedGenerationUploadCapability,
            object: &mut crate::generation_object_spool::VerifiedGenerationObjectFile,
        ) -> Result<(), Self::Error> {
            object
                .recheck_and_rewind()
                .map_err(|_| BridgePortError::InvalidResponse)?;
            self.calls += 1;
            self.exact_bytes.clear();
            std::io::copy(object.reader(), &mut self.exact_bytes)
                .map_err(|_| BridgePortError::Unavailable)?;
            object
                .recheck_and_rewind()
                .map_err(|_| BridgePortError::InvalidResponse)?;
            Ok(())
        }
    }

    #[test]
    fn retained_live_retry_requires_exact_original_provenance_and_d1_positive()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        // Lone intent is NOT an uploaded exact N+1.
        persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
        let mut no_network = Transport::default();
        assert_eq!(
            super::confirm_retained_exact_retry_nonapplication(
                &root,
                &fixture.lease,
                &mut no_network,
            ),
            Err(RestartExactLocalCompletionError::LocalEvidenceChanged),
        );
        assert!(no_network.paths.is_empty());
        persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
        retire_local_unsynced_after_exact_checkpoint(
            &root,
            &source,
            &fixture.lease,
            &inspect_exact_save_attempt(
                &root,
                &fixture.tenant,
                &fixture.profile,
                fixture.prepared.candidate_workspace().generation_id(),
            )?
            .ok_or("missing exact checkpoint")?,
        )?;
        let mut allowed = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            super::confirm_retained_exact_retry_nonapplication(&root, &fixture.lease, &mut allowed,),
            Ok(true),
        );
        assert_eq!(allowed.paths.len(), 1);
        assert!(allowed.paths[0].ends_with("/generation-successor/retry-decision"));
        let mut blocked = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"verdict":"BLOCKED"}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            super::confirm_retained_exact_retry_nonapplication(&root, &fixture.lease, &mut blocked,),
            Ok(false),
        );
        let foreign = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_forged_lost_writer")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_forged_lost_writer")?,
        )?;
        let mut foreign_transport = Transport::default();
        assert_eq!(
            super::confirm_retained_exact_retry_nonapplication(
                &root,
                &foreign,
                &mut foreign_transport,
            ),
            Err(RestartExactLocalCompletionError::LocalEvidenceChanged),
        );
        assert!(foreign_transport.paths.is_empty());
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        Ok(())
    }

    #[test]
    fn fresh_retry_resumes_exact_ciphertext_and_retains_checkpoint_until_active_exact()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
        let expected = fixture.prepared.sealed().container();
        let fresh = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_retry_fresh_authorized")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_retry_fresh_authorized")?,
        )?;
        let mut put = RecoveryPut::default();
        let mut transport = Transport {
            responses: VecDeque::from([
                MachineHttpResponse::new(
                    200,
                    br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
                ),
                MachineHttpResponse::new(
                    200,
                    br#"{"state":"uploadRequired","method":"PUT","url":"https://r2.example.test/exact","headers":[{"name":"x-amz-date","value":"20261026T000000Z"}],"expiresSeconds":120}"#.to_vec(),
                ),
                MachineHttpResponse::new(
                    200,
                    br#"{"state":"verified","method":null,"url":null,"headers":[],"expiresSeconds":null}"#.to_vec(),
                ),
                MachineHttpResponse::new(200, br#"{"outcome":"ACTIVATED"}"#.to_vec()),
            ]),
            paths: Vec::new(),
        };
        assert_eq!(
            super::resume_exact_successor_under_fresh_lease(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
                &mut transport,
                &mut put,
            ),
            Ok(true),
        );
        assert_eq!(put.calls, 1);
        assert_eq!(put.exact_bytes, expected);
        assert_eq!(transport.paths.len(), 4);
        assert!(transport.paths[0].ends_with("/generation-successor/retry-decision"));
        assert!(transport.paths[1].ends_with("/generation-successor/upload-capability"));
        assert!(transport.paths[2].ends_with("/generation-successor/upload-capability"));
        assert!(transport.paths[3].ends_with("/generation-successor/commit"));
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        assert_eq!(std::fs::read(source.path().join("prefs.js"))?, b"save");
        Ok(())
    }

    #[test]
    fn rejected_or_uncertain_retry_does_not_put_commit_or_remove_checkpoint()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
        let fresh = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_retry_rejected")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_retry_rejected")?,
        )?;
        let mut uploader = RecoveryPut::default();
        let mut denied = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"verdict":"BLOCKED"}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            super::resume_exact_successor_under_fresh_lease(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
                &mut denied,
                &mut uploader,
            ),
            Ok(false),
        );
        assert_eq!(denied.paths.len(), 1);
        assert_eq!(uploader.calls, 0);
        let mut lost_commit = Transport {
            responses: VecDeque::from([
                MachineHttpResponse::new(
                    200,
                    br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
                ),
                MachineHttpResponse::new(
                    200,
                    br#"{"state":"verified","method":null,"url":null,"headers":[],"expiresSeconds":null}"#.to_vec(),
                ),
                MachineHttpResponse::new(503, Vec::new()),
            ]),
            paths: Vec::new(),
        };
        assert_eq!(
            super::resume_exact_successor_under_fresh_lease(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
                &mut lost_commit,
                &mut uploader,
            ),
            Err(RestartExactLocalCompletionError::ControlPlane(
                ShippingControlPlaneError::HttpServerUncertain,
            )),
        );
        assert_eq!(lost_commit.paths.len(), 3);
        assert_eq!(uploader.calls, 0);
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        let mut stale = Transport::default();
        assert_eq!(
            super::resume_exact_successor_under_fresh_lease(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fixture.lease,
                &mut stale,
                &mut uploader,
            ),
            Err(RestartExactLocalCompletionError::WriterOrLockUnresolved),
        );
        assert!(stale.paths.is_empty());
        let foreign = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_retry_foreign_device")?,
            DeviceId::parse("device_retry_foreign_device")?,
            fresh.epoch() + 1,
            FencingToken::parse("fence_retry_foreign_device")?,
        )?;
        let mut no_network = Transport::default();
        assert_eq!(
            super::resume_exact_successor_under_fresh_lease(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &foreign,
                &mut no_network,
                &mut uploader,
            ),
            Err(RestartExactLocalCompletionError::WriterOrLockUnresolved),
        );
        assert!(no_network.paths.is_empty());
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        Ok(())
    }

    #[test]
    fn lone_intent_refuses_foreign_stale_and_changed_claims_before_d1()
    -> Result<(), Box<dyn std::error::Error>> {
        // These checks reject BEFORE size preflight, so a large sparse payload
        // would add costly inventory reads without proving more authority.
        for case in 0..4 {
            let fixture = Fixture::new()?;
            let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
            let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
            let native = source.path().join("user_data");
            std::fs::create_dir_all(&native)?;
            let wal = native.join("cookies.sqlite-wal");
            std::fs::write(&wal, b"native-wal-original")?;
            persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
            let prior_inventory = source.inventory()?;
            let device = if case == 1 {
                DeviceId::parse("device_foreign_oversize_rescue")?
            } else {
                fixture.lease.device_id().clone()
            };
            let epoch = if case == 0 {
                fixture.lease.epoch()
            } else {
                fixture.lease.epoch() + 1
            };
            let fresh = ProfileLease::issue(
                fixture.tenant.clone(),
                fixture.profile.clone(),
                SessionId::parse("session_oversize_unauthorized_claim")?,
                device,
                epoch,
                FencingToken::parse("fence_oversize_unauthorized_claim")?,
            )?;
            let selected = if case == 2 {
                GenerationId::parse("generation_oversize_foreign_server_selection")?
            } else {
                fixture.base.clone()
            };
            if case == 3 {
                std::fs::write(
                    source.path().join("prefs.js"),
                    b"source-changed-after-close",
                )?;
                assert_ne!(source.inventory()?, prior_inventory);
            }
            let bytes_before = source.inventory()?;
            let mut network = Transport {
                responses: VecDeque::from([MachineHttpResponse::new(
                    200,
                    br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
                )]),
                paths: Vec::new(),
            };
            let mut sealer = Sealer;
            let mut upload = RecoveryPut::default();
            assert_eq!(
                super::resume_lone_local_unsynced_under_fresh_lease(
                    &root,
                    &fixture.tenant,
                    &fixture.profile,
                    &selected,
                    &fresh,
                    &mut sealer,
                    &mut network,
                    &mut upload,
                ),
                Err(if case == 3 {
                    RestartExactLocalCompletionError::LocalEvidenceChanged
                } else {
                    RestartExactLocalCompletionError::WriterOrLockUnresolved
                }),
                "case={case}"
            );
            assert!(
                network.paths.is_empty(),
                "case={case}: D1 must not be called"
            );
            assert_eq!(upload.calls, 0, "case={case}: R2 must not be called");
            assert_eq!(source.inventory()?, bytes_before);
            assert_eq!(std::fs::read(&wal)?, b"native-wal-original");
            assert!(has_unresolved_save_attempt_for_profile(
                &root,
                &fixture.tenant,
                &fixture.profile,
            )?);
        }
        Ok(())
    }

    #[test]
    fn lone_intent_obeys_explicit_server_denial_without_rescue_open()
    -> Result<(), Box<dyn std::error::Error>> {
        // Server denial precedes native-size preflight and is deliberately
        // tested with small real WAL bytes, not a huge sparse object.
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        let native = source.path().join("user_data");
        std::fs::create_dir_all(&native)?;
        let wal = native.join("cookies.sqlite-wal");
        std::fs::write(&wal, b"native-wal-stays-local")?;
        let original = source.inventory()?;
        persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
        let fresh = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_oversize_denied")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_oversize_denied")?,
        )?;
        let candidate = crate::shipping_save_attempt::deterministic_lone_unsynced_successor(
            &root,
            &fixture.tenant,
            &fixture.profile,
            &fixture.base,
            &fresh,
        )?
        .ok_or("expected deterministic successor")?;
        let mut network = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"verdict":"BLOCKED"}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        let mut sealer = Sealer;
        let mut upload = RecoveryPut::default();
        assert_eq!(
            super::resume_lone_local_unsynced_under_fresh_lease(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
                &mut sealer,
                &mut network,
                &mut upload,
            ),
            Ok(false)
        );
        assert_eq!(network.paths.len(), 1);
        assert!(network.paths[0].ends_with("/generation-successor/local-unsynced/retry-decision"));
        assert_eq!(upload.calls, 0);
        assert!(
            root.open_generation(&fixture.tenant, &fixture.profile, &candidate)
                .is_err()
        );
        assert_eq!(source.inventory()?, original);
        assert_eq!(std::fs::read(&wal)?, b"native-wal-stays-local");
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        Ok(())
    }

    #[test]
    fn fresh_authorized_oversize_recovery_rejects_before_clone_sealing_and_put()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::generation_snapshot::MAX_STREAM_WORKSPACE_SNAPSHOT_BYTES;

        for framing_exceeds_limit in [false, true] {
            let fixture = Fixture::new()?;
            let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
            let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
            let native = source.path().join("user_data");
            std::fs::create_dir_all(&native)?;
            let wal = native.join("cookies.sqlite-wal");
            std::fs::write(&wal, b"original-oversized-native-wal")?;
            let filler_path = native.join("oversized-indexeddb-native.bin");
            let filler = std::fs::File::create(&filler_path)?;
            let original_bytes = source.inventory()?.total_bytes();
            let limit = MAX_STREAM_WORKSPACE_SNAPSHOT_BYTES;
            let native_target = if framing_exceeds_limit {
                limit - 1
            } else {
                limit + 1
            };
            assert!(original_bytes < native_target);
            filler.set_len(native_target - original_bytes)?;
            filler.sync_all()?;

            let original_inventory = source.inventory()?;
            assert_eq!(original_inventory.total_bytes(), native_target);
            persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
            let fresh = ProfileLease::issue(
                fixture.tenant.clone(),
                fixture.profile.clone(),
                SessionId::parse("session_oversize_fresh_retry")?,
                fixture.lease.device_id().clone(),
                fixture.lease.epoch() + 1,
                FencingToken::parse("fence_oversize_fresh_retry")?,
            )?;
            let candidate = crate::shipping_save_attempt::deterministic_lone_unsynced_successor(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
            )?
            .ok_or("deterministic successor missing")?;
            let mut network = Transport {
                responses: VecDeque::from([MachineHttpResponse::new(
                    200,
                    br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
                )]),
                paths: Vec::new(),
            };
            let mut sealer = Sealer;
            let mut upload = RecoveryPut::default();
            assert_eq!(
                super::resume_lone_local_unsynced_under_fresh_lease(
                    &root,
                    &fixture.tenant,
                    &fixture.profile,
                    &fixture.base,
                    &fresh,
                    &mut sealer,
                    &mut network,
                    &mut upload,
                ),
                Err(RestartExactLocalCompletionError::NativeSnapshotTooLarge),
            );
            assert_eq!(network.paths.len(), 1);
            assert!(
                network.paths[0].ends_with("/generation-successor/local-unsynced/retry-decision")
            );
            assert_eq!(upload.calls, 0);
            assert!(
                root.open_generation(&fixture.tenant, &fixture.profile, &candidate)
                    .is_err()
            );
            assert_eq!(source.inventory()?, original_inventory);
            assert_eq!(std::fs::read(&wal)?, b"original-oversized-native-wal");
            assert_eq!(std::fs::read(source.path().join("prefs.js"))?, b"save");
            assert!(has_unresolved_save_attempt_for_profile(
                &root,
                &fixture.tenant,
                &fixture.profile,
            )?);
            assert!(
                discover_unresolved_streaming_exact_save_attempt(
                    &root,
                    &fixture.tenant,
                    &fixture.profile,
                )
                .is_err(),
                "lone LOCAL_UNSYNCED was not sealed into a BPAT"
            );
        }
        Ok(())
    }

    #[test]
    fn offline_first_seal_transport_loss_preserves_exact_native_intent_without_put()
    -> Result<(), Box<dyn std::error::Error>> {
        // Two interruption points: before the first fresh D1 decision and
        // after sealing exactly one N+1 but before the second D1 decision.
        // Neither may turn the old fence into upload authority.
        for first_decision_confirmed in [false, true] {
            let fixture = Fixture::new()?;
            let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
            let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
            let original = std::fs::read(source.path().join("prefs.js"))?;
            persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
            let fresh = ProfileLease::issue(
                fixture.tenant.clone(),
                fixture.profile.clone(),
                SessionId::parse("session_offline_transport_reconnect")?,
                fixture.lease.device_id().clone(),
                fixture.lease.epoch() + 1,
                FencingToken::parse("fence_offline_transport_reconnect")?,
            )?;
            let mut transport = Transport::default();
            if first_decision_confirmed {
                transport.responses.push_back(MachineHttpResponse::new(
                    200,
                    br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
                ));
            }
            let mut sealer = Sealer;
            let mut upload = RecoveryPut::default();
            assert_eq!(
                super::resume_lone_local_unsynced_under_fresh_lease(
                    &root,
                    &fixture.tenant,
                    &fixture.profile,
                    &fixture.base,
                    &fresh,
                    &mut sealer,
                    &mut transport,
                    &mut upload,
                ),
                Err(RestartExactLocalCompletionError::ControlPlane(
                    ShippingControlPlaneError::Transport
                ))
            );
            assert_eq!(
                transport.paths.len(),
                if first_decision_confirmed { 2 } else { 1 }
            );
            assert_eq!(upload.calls, 0, "cloud PUT without fresh D1 authority");
            assert_eq!(std::fs::read(source.path().join("prefs.js"))?, original);
            assert!(
                has_unresolved_save_attempt_for_profile(&root, &fixture.tenant, &fixture.profile)?,
                "offline LOCAL_UNSYNCED or first sealed BPAT was discarded"
            );
            let sealed = discover_unresolved_streaming_exact_save_attempt(
                &root,
                &fixture.tenant,
                &fixture.profile,
            );
            if first_decision_confirmed {
                assert!(
                    sealed?.is_some(),
                    "first seal must remain durable for next claim"
                );
            } else {
                assert!(
                    sealed.is_err(),
                    "unsealed intent must not be treated as a BPAT"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn fresh_lone_intent_first_seals_then_commit_and_next_claim_finishes_active_exact()
    -> Result<(), Box<dyn std::error::Error>> {
        // The third case is above the former 64 MiB in-memory limit. It
        // proves the actual K1 post-crash first-seal/retry/binding path uses
        // the disk-backed BPAT, not merely the ordinary K2 Save happy path.
        for (existing_clone, large_native_profile) in [(false, false), (true, false), (true, true)]
        {
            let fixture = Fixture::new()?;
            let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
            let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
            if large_native_profile {
                let native = source.path().join("user_data");
                std::fs::create_dir_all(&native)?;
                let wal = std::fs::File::create(native.join("cookies.sqlite-wal"))?;
                wal.set_len(65 * 1024 * 1024)?;
                wal.sync_all()?;
            }
            persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
            let fresh = ProfileLease::issue(
                fixture.tenant.clone(),
                fixture.profile.clone(),
                SessionId::parse("session_reseal_fresh")?,
                fixture.lease.device_id().clone(),
                fixture.lease.epoch() + 1,
                FencingToken::parse("fence_reseal_fresh")?,
            )?;
            let candidate = crate::shipping_save_attempt::deterministic_lone_unsynced_successor(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
            )?
            .ok_or("missing deterministic candidate")?;
            if existing_clone {
                let precrash = crate::local_profile::RecoveryClone::create(
                    &source,
                    &root,
                    &fixture.tenant,
                    &fixture.profile,
                    &candidate,
                )?;
                assert_eq!(precrash.verify_clone_only()?, source.inventory()?);
            }
            let renewed = ProfileLease::issue(
                fixture.tenant.clone(),
                fixture.profile.clone(),
                SessionId::parse("session_reseal_after_another_crash")?,
                fixture.lease.device_id().clone(),
                fixture.lease.epoch() + 2,
                FencingToken::parse("fence_reseal_after_another_crash")?,
            )?;
            assert_eq!(
                crate::shipping_save_attempt::deterministic_lone_unsynced_successor(
                    &root,
                    &fixture.tenant,
                    &fixture.profile,
                    &fixture.base,
                    &renewed,
                )?,
                Some(candidate.clone()),
                "interrupted clone may never cause N+2",
            );
            let mut network = Transport {
                responses: VecDeque::from([
                    MachineHttpResponse::new(
                        200, br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
                    ),
                    MachineHttpResponse::new(
                        200, br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
                    ),
                    MachineHttpResponse::new(
                        200,
                        br#"{"state":"verified","method":null,"url":null,"headers":[],"expiresSeconds":null}"#.to_vec(),
                    ),
                    MachineHttpResponse::new(
                        200, br#"{"outcome":"ACTIVATED"}"#.to_vec(),
                    ),
                ]),
                paths: Vec::new(),
            };
            let mut sealer = Sealer;
            let mut upload = RecoveryPut::default();
            assert_eq!(
                super::resume_lone_local_unsynced_under_fresh_lease(
                    &root,
                    &fixture.tenant,
                    &fixture.profile,
                    &fixture.base,
                    &fresh,
                    &mut sealer,
                    &mut network,
                    &mut upload,
                ),
                Ok(true),
            );
            assert_eq!(network.paths.len(), 4);
            assert!(
                network.paths[0].ends_with("/generation-successor/local-unsynced/retry-decision")
            );
            assert!(network.paths[1].ends_with("/generation-successor/retry-decision"));
            assert!(network.paths[3].ends_with("/generation-successor/commit"));
            assert_eq!(upload.calls, 0);
            assert!(has_unresolved_save_attempt_for_profile(
                &root,
                &fixture.tenant,
                &fixture.profile,
            )?);
            let exact = discover_unresolved_streaming_exact_save_attempt(
                &root,
                &fixture.tenant,
                &fixture.profile,
            )?
            .ok_or("sealed streamed checkpoint was not preserved")?;
            assert!(exact.first_seal_under_current_lease(&fresh));
            assert_eq!(exact.successor_id(), candidate.as_str());
            if large_native_profile {
                assert!(
                    exact.container_bytes() > 64 * 1024 * 1024,
                    "recovered K1 checkpoint must contain the large native WAL"
                );
            }
            assert_eq!(std::fs::read(source.path().join("prefs.js"))?, b"save");
            let mut active = Transport {
                responses: VecDeque::from([MachineHttpResponse::new(
                    200,
                    br#"{"activeExact":true}"#.to_vec(),
                )]),
                paths: Vec::new(),
            };
            assert_eq!(
                complete_active_exact_after_restart(
                    &root,
                    &fixture.tenant,
                    &fixture.profile,
                    &candidate,
                    &renewed,
                    &mut active,
                ),
                Ok(RestartExactLocalCompletion::ActiveExactLocalReady),
            );
            assert!(!has_unresolved_save_attempt_for_profile(
                &root,
                &fixture.tenant,
                &fixture.profile,
            )?);
            let candidate_workspace =
                root.open_generation(&fixture.tenant, &fixture.profile, &candidate)?;
            assert_eq!(
                std::fs::read(candidate_workspace.path().join("prefs.js"))?,
                b"save"
            );
            if large_native_profile {
                assert_eq!(
                    std::fs::metadata(
                        candidate_workspace
                            .path()
                            .join("user_data/cookies.sqlite-wal")
                    )?
                    .len(),
                    65 * 1024 * 1024,
                    "authorized ACTIVE_EXACT N+1 must retain every native WAL byte"
                );
            }
            let binding = load_materialization_binding(
                &candidate_workspace,
                &fixture.tenant,
                &fixture.profile,
                &candidate,
            )?;
            assert_eq!(binding.source_container_sha256(), exact.container_digest());
        }
        Ok(())
    }

    #[test]
    fn lost_first_lone_commit_response_reuses_original_streamed_n_plus_one_after_restart()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
        let first = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_lone_first_lost_commit")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_lone_first_lost_commit")?,
        )?;
        let candidate = crate::shipping_save_attempt::deterministic_lone_unsynced_successor(
            &root,
            &fixture.tenant,
            &fixture.profile,
            &fixture.base,
            &first,
        )?
        .ok_or("original N+1 missing")?;
        let mut first_network = Transport {
            responses: VecDeque::from([
                MachineHttpResponse::new(
                    200,
                    br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
                ),
                MachineHttpResponse::new(
                    200,
                    br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
                ),
                MachineHttpResponse::new(
                    200,
                    br#"{"state":"verified","method":null,"url":null,"headers":[],"expiresSeconds":null}"#.to_vec(),
                ),
                MachineHttpResponse::new(503, Vec::new()),
            ]),
            paths: Vec::new(),
        };
        let mut sealer = Sealer;
        let mut put = RecoveryPut::default();
        assert_eq!(
            super::resume_lone_local_unsynced_under_fresh_lease(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &first,
                &mut sealer,
                &mut first_network,
                &mut put,
            ),
            Err(RestartExactLocalCompletionError::ControlPlane(
                ShippingControlPlaneError::HttpServerUncertain,
            )),
        );
        assert_eq!(first_network.paths.len(), 4);
        assert_eq!(put.calls, 0);
        let before = discover_unresolved_streaming_exact_save_attempt(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?
        .ok_or("lost commit must retain fsynced BPAT")?;
        assert!(before.first_seal_under_current_lease(&first));
        assert_eq!(before.successor_id(), candidate.as_str());
        let original_digest = before.container_digest().to_owned();
        drop(before);
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);

        // Fresh coordinator authority is mandatory after another process
        // restart; old lease cannot repeat PUT/commit or create N+2.
        let renewed = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_lone_lost_commit_reauthorized")?,
            fixture.lease.device_id().clone(),
            first.epoch() + 1,
            FencingToken::parse("fence_lone_lost_commit_reauthorized")?,
        )?;
        assert_eq!(
            crate::shipping_save_attempt::deterministic_lone_unsynced_successor(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &renewed,
            )?,
            Some(candidate.clone()),
        );
        let mut stale = Transport::default();
        assert_eq!(
            super::resume_exact_successor_under_fresh_lease(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fixture.lease,
                &mut stale,
                &mut put,
            ),
            Err(RestartExactLocalCompletionError::WriterOrLockUnresolved),
        );
        assert!(stale.paths.is_empty());

        let mut retry = Transport {
            responses: VecDeque::from([
                MachineHttpResponse::new(
                    200,
                    br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
                ),
                MachineHttpResponse::new(
                    200,
                    br#"{"state":"verified","method":null,"url":null,"headers":[],"expiresSeconds":null}"#.to_vec(),
                ),
                MachineHttpResponse::new(
                    200,
                    br#"{"outcome":"ACTIVATED"}"#.to_vec(),
                ),
            ]),
            paths: Vec::new(),
        };
        assert_eq!(
            super::resume_exact_successor_under_fresh_lease(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &renewed,
                &mut retry,
                &mut put,
            ),
            Ok(true),
        );
        assert_eq!(retry.paths.len(), 3);
        assert_eq!(put.calls, 0);
        let exact = discover_unresolved_streaming_exact_save_attempt(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?
        .ok_or("original N+1 checkpoint lost on authorized retry")?;
        assert_eq!(exact.successor_id(), candidate.as_str());
        assert_eq!(exact.container_digest(), original_digest);
        assert_eq!(std::fs::read(source.path().join("prefs.js"))?, b"save");

        let active_lease = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_lone_lost_commit_active")?,
            fixture.lease.device_id().clone(),
            renewed.epoch() + 1,
            FencingToken::parse("fence_lone_lost_commit_active")?,
        )?;
        let mut active = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":true}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &candidate,
                &active_lease,
                &mut active,
            ),
            Ok(RestartExactLocalCompletion::ActiveExactLocalReady),
        );
        assert!(!has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        let restored = root.open_generation(&fixture.tenant, &fixture.profile, &candidate)?;
        assert_eq!(std::fs::read(restored.path().join("prefs.js"))?, b"save");
        let binding =
            load_materialization_binding(&restored, &fixture.tenant, &fixture.profile, &candidate)?;
        assert_eq!(binding.source_container_sha256(), original_digest);
        Ok(())
    }

    #[test]
    fn partial_or_mutated_interrupted_lone_clone_never_seals_or_uploads()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_local_unsynced_intent(&root, &source, &fixture.lease)?;
        let fresh = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_partial_clone_retry")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_partial_clone_retry")?,
        )?;
        let candidate = crate::shipping_save_attempt::deterministic_lone_unsynced_successor(
            &root,
            &fixture.tenant,
            &fixture.profile,
            &fixture.base,
            &fresh,
        )?
        .ok_or("candidate missing")?;
        let incomplete = root.create_generation(&fixture.tenant, &fixture.profile, &candidate)?;
        std::fs::write(
            incomplete.path().join("prefs.js"),
            b"malformed-staged-native-file",
        )?;
        let untouched = std::fs::read(incomplete.path().join("prefs.js"))?;
        let mut network = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"verdict":"NOT_APPLIED_RETRYABLE"}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        let mut sealer = Sealer;
        let mut upload = RecoveryPut::default();
        assert_eq!(
            super::resume_lone_local_unsynced_under_fresh_lease(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fresh,
                &mut sealer,
                &mut network,
                &mut upload,
            ),
            Err(RestartExactLocalCompletionError::LocalEvidenceChanged),
        );
        assert_eq!(network.paths.len(), 1);
        assert_eq!(upload.calls, 0);
        assert_eq!(
            std::fs::read(incomplete.path().join("prefs.js"))?,
            untouched
        );
        assert_eq!(std::fs::read(source.path().join("prefs.js"))?, b"save");
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        assert!(
            discover_unresolved_exact_save_attempt(&root, &fixture.tenant, &fixture.profile,)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn active_exact_foreign_binding_retains_checkpoint_and_releases_owned_lock()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
        let successor = fixture.prepared.candidate_workspace().generation_id();
        let parent = fixture
            .prepared
            .candidate_workspace()
            .path()
            .parent()
            .ok_or("candidate parent missing")?;
        let foreign = parent.join(format!(".{}.materialization", successor.as_str()));
        std::fs::write(&foreign, b"foreign-materialization-must-not-be-overwritten")?;
        let current = ProfileLease::issue(
            fixture.tenant.clone(),
            fixture.profile.clone(),
            SessionId::parse("session_conflicting_binding")?,
            fixture.lease.device_id().clone(),
            fixture.lease.epoch() + 1,
            FencingToken::parse("fence_conflicting_binding")?,
        )?;
        let mut transport = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":true}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            complete_active_exact_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                successor,
                &current,
                &mut transport,
            ),
            Err(RestartExactLocalCompletionError::BindingOrRetirementFailed),
        );
        assert_eq!(transport.paths.len(), 1);
        assert!(has_unresolved_save_attempt_for_profile(
            &root,
            &fixture.tenant,
            &fixture.profile,
        )?);
        assert_eq!(
            std::fs::read(&foreign)?,
            b"foreign-materialization-must-not-be-overwritten",
        );
        assert!(!source.path().join(".profile-platform.lock").exists());
        assert_eq!(
            std::fs::read(
                fixture
                    .prepared
                    .candidate_workspace()
                    .path()
                    .join("prefs.js")
            )?,
            b"save",
        );
        Ok(())
    }

    #[test]
    fn malformed_upload_capability_fails_closed() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let transport = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"state":"uploadRequired","method":"GET","url":"http://bad.example/object","headers":[],"expiresSeconds":0}"#
                    .to_vec(),
            )]),
            paths: Vec::new(),
        };
        let mut sealer = Sealer;
        let mut client = ControlPlaneGenerationSuccessor::new(transport, &mut sealer);
        assert!(matches!(
            client.upload_authorization(
                &fixture.tenant,
                &fixture.profile,
                &fixture.base,
                &fixture.prepared,
                &fixture.lease,
            ),
            Err(GenerationSuccessorControlError::ControlPlane(_))
        ));
        Ok(())
    }
    #[test]
    fn read_only_observe_recovers_exact_committed_answer_without_old_fencing_token()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = MaterializationRoot::open_or_create(&fixture.root_path)?;
        let source = root.open_generation(&fixture.tenant, &fixture.profile, &fixture.base)?;
        persist_exact_save_attempt(&root, &source, &fixture.prepared, &fixture.lease)?;
        let successor = fixture.prepared.candidate_workspace().generation_id();

        let mut transport = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":true}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert!(observe_retained_successor_after_restart(
            &root,
            &fixture.tenant,
            &fixture.profile,
            successor,
            &mut transport,
        )?);
        assert_eq!(transport.paths.len(), 1);
        assert!(transport.paths[0].ends_with("/generation-successor/observe"));
        assert!(!transport.paths[0].ends_with("/commit"));

        // No one supplied the successor ID or the former lease after restart.
        // The discovered local exact checkpoint produces only ONE read-only
        // server observe; it must not repeat the old fence or any cloud PUT.
        let mut discovered = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":true}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            observe_discovered_successor_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &mut discovered,
            )?,
            RestartExactCommitObservation::ActiveExact
        );
        assert_eq!(discovered.paths.len(), 1);
        assert!(discovered.paths[0].ends_with("/generation-successor/observe"));
        let mut unrelated = Transport::default();
        assert_eq!(
            observe_discovered_successor_after_restart(
                &root,
                &fixture.tenant,
                &ProfileId::parse("profile_unrelated_pending_recovery")?,
                &mut unrelated,
            )?,
            RestartExactCommitObservation::NoCanonicalCheckpoint
        );
        assert!(unrelated.paths.is_empty());

        // A negative exact-pointer observation is NOT proof of an unapplied
        // command and NEVER permits a blind retry using the old fencing token.
        let mut not_active = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":false}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert_eq!(
            observe_discovered_successor_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                &mut not_active,
            )?,
            RestartExactCommitObservation::NotActiveExact
        );
        assert_eq!(not_active.paths.len(), 1);
        assert!(not_active.paths[0].ends_with("/generation-successor/observe"));

        let mut uncertain = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":false}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert!(!observe_retained_successor_after_restart(
            &root,
            &fixture.tenant,
            &fixture.profile,
            successor,
            &mut uncertain,
        )?);
        assert_eq!(uncertain.paths.len(), 1);

        let mut malformed = Transport {
            responses: VecDeque::from([MachineHttpResponse::new(
                200,
                br#"{"activeExact":true,"untrustedField":1}"#.to_vec(),
            )]),
            paths: Vec::new(),
        };
        assert!(
            observe_retained_successor_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                successor,
                &mut malformed,
            )
            .is_err()
        );

        // A failed authoritative read never grants a publish/reopen outcome.
        // Preserve its error category: an explicit server refusal is not a
        // dropped response and must not be misreported as retryable transport.
        for status in [401, 403, 409, 408, 429, 500, 502, 503, 504] {
            let mut rejected = Transport {
                responses: VecDeque::from([MachineHttpResponse::new(status, Vec::new())]),
                paths: Vec::new(),
            };
            assert_eq!(
                observe_retained_successor_after_restart(
                    &root,
                    &fixture.tenant,
                    &fixture.profile,
                    successor,
                    &mut rejected,
                ),
                Err(if matches!(status, 408 | 429) || status >= 500 {
                    ShippingControlPlaneError::HttpServerUncertain
                } else {
                    ShippingControlPlaneError::HttpStatus
                })
            );
            assert_eq!(rejected.paths.len(), 1);
        }
        let mut unavailable = Transport::default();
        assert_eq!(
            observe_retained_successor_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                successor,
                &mut unavailable,
            ),
            Err(ShippingControlPlaneError::Transport)
        );
        assert_eq!(unavailable.paths.len(), 1);

        let mutated = fixture
            .prepared
            .candidate_workspace()
            .path()
            .join("prefs.js");
        std::fs::write(mutated, b"mutated-after-checkpoint")?;
        let mut never_network = Transport::default();
        assert!(
            observe_retained_successor_after_restart(
                &root,
                &fixture.tenant,
                &fixture.profile,
                successor,
                &mut never_network,
            )
            .is_err()
        );
        assert!(never_network.paths.is_empty());
        Ok(())
    }
}
