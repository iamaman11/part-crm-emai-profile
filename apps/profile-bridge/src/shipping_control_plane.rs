use crate::dirty_generation::{
    GenerationWriteAdmission, GenerationWriteAdmissionPort, WriteAdmissionFailure,
};
use crate::generation_reopen::{GenerationDownloadCapability, GenerationReopenControlPort};
use application_ports::{ProfileCoordinatorPort, ProfileCoordinatorRuntimePort};
use bridge_domain::ClaimUri;
use control_plane_contract::coordinator_api::{
    CoordinatorCommandDto, CoordinatorCommandRequestDto, CoordinatorNativeActivityDto,
    CoordinatorOutcomeDto, CoordinatorReleaseDispositionDto, CoordinatorResponseDto,
    CoordinatorStatusDto,
};
use control_plane_contract::generation_admission_api::{
    BRIDGE_GENERATION_WRITE_ADMISSION_PATH_TEMPLATE, BridgeGenerationWriteAdmissionRequest,
    BridgeGenerationWriteAdmissionResponse,
};
use control_plane_contract::generation_reopen_api::{
    BRIDGE_PROFILE_GENERATION_DOWNLOAD_CAPABILITY_PATH_TEMPLATE,
    BRIDGE_PROFILE_GENERATION_PREDECESSOR_DOWNLOAD_PATH_TEMPLATE,
    BRIDGE_PROFILE_GENERATION_WORKING_PROOF_PATH_TEMPLATE,
    BridgeGenerationDownloadCapabilityRequest, BridgeGenerationDownloadCapabilityResponse,
    BridgeGenerationWorkingProofRequest, GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS,
};
use control_plane_contract::profile_generation_api::{
    BRIDGE_PROFILE_CURRENT_COLD_RETIREMENT_PATH_TEMPLATE, BridgeCurrentColdRetirementRequest,
    BridgeCurrentColdRetirementResponse,
};
use control_plane_contract::profile_launch_api::{
    BRIDGE_PROFILE_COORDINATOR_PATH_TEMPLATE, BRIDGE_PROFILE_LAUNCH_REDEMPTION_PATH,
    BridgeProfileLaunchRedemptionProjection, BridgeProfileLaunchRedemptionRequest,
};
use control_plane_contract::public_api::{ProblemPayload, problem_type_for_code};
use encrypted_generation_domain::{
    MAX_GENERATION_METADATA_PRELUDE_BYTES, MAX_STREAM_CONTAINER_BYTES,
    canonical_generation_object_key, inspect_generation_metadata_prelude,
};
use profile_platform_primitives::{
    ActorContext, ActorId, CorrelationId, DeviceId, FencingToken, GenerationId, IdempotencyKey,
    LaunchIntentId, ProfileId, SessionId, TenantId, TenantScope, UnixMillis,
};
use session_domain::ProfileLease;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);
const MAX_SEALING_MATERIAL_RESPONSE_BYTES: usize = 1_024;
const MAX_REOPEN_DOWNLOAD_CAPABILITY_RESPONSE_BYTES: usize = 8_192;
const MAX_SIGNED_GENERATION_DOWNLOAD_URL_BYTES: usize = 4_096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SyncEnrollmentFailureKind {
    LeaseConflict,
    ServiceUncertain,
    Other,
}

pub trait SyncEnrollmentPort {
    type Error;

    fn classify_error(_error: &Self::Error) -> SyncEnrollmentFailureKind {
        SyncEnrollmentFailureKind::Other
    }

    fn redeem_claim(
        &mut self,
        claim: &ClaimUri,
        device_id: &DeviceId,
        now: UnixMillis,
    ) -> Result<SyncEnrollment, Self::Error>;
}

/// Fresh server-side lease/launch result used only by the existing Sync path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyncEnrollment {
    actor: ActorContext,
    profile_id: ProfileId,
    generation_id: GenerationId,
    launch_intent_id: LaunchIntentId,
}

impl SyncEnrollment {
    #[must_use]
    pub const fn new(
        actor: ActorContext,
        profile_id: ProfileId,
        generation_id: GenerationId,
        launch_intent_id: LaunchIntentId,
    ) -> Self {
        Self {
            actor,
            profile_id,
            generation_id,
            launch_intent_id,
        }
    }

    #[must_use]
    pub const fn actor(&self) -> &ActorContext {
        &self.actor
    }

    #[must_use]
    pub const fn profile_id(&self) -> &ProfileId {
        &self.profile_id
    }

    #[must_use]
    pub const fn generation_id(&self) -> &GenerationId {
        &self.generation_id
    }

    #[must_use]
    pub const fn launch_intent_id(&self) -> &LaunchIntentId {
        &self.launch_intent_id
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MachineHttpMethod {
    Get,
    PostJson,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MachineHttpResponse {
    status: u16,
    body: Vec<u8>,
}

impl MachineHttpResponse {
    #[must_use]
    pub const fn new(status: u16, body: Vec<u8>) -> Self {
        Self { status, body }
    }

    #[must_use]
    pub const fn status(&self) -> u16 {
        self.status
    }

    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

/// Narrow machine-authenticated HTTP effect used by the shipping Bridge adapters.
///
/// Route and payload semantics stay owned by `control-plane-contract`; concrete Windows TLS and
/// certificate-store behavior belongs to the outer native adapter.
pub trait MachineHttpPort {
    type Error;

    fn request(
        &mut self,
        method: MachineHttpMethod,
        path: &str,
        correlation_id: &CorrelationId,
        body: Option<&[u8]>,
    ) -> Result<MachineHttpResponse, Self::Error>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShippingControlPlaneError {
    Transport,
    // The server returned 408/429/5xx after a state-changing coordinator request.
    // Its effect may have applied; this is NOT a renewed lease or an ACL refusal.
    HttpServerUncertain,
    LaunchLeaseConflict,
    HttpStatus,
    InvalidResponse,
    Clock,
}

impl core::fmt::Display for ShippingControlPlaneError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            Self::Transport => "machine-authenticated control-plane transport failed",
            Self::HttpServerUncertain => {
                "coordinator timeout, throttle or server response is uncertain; previous authority was not extended"
            }
            Self::LaunchLeaseConflict => "launch refused: verified coordinator lease conflict",
            Self::HttpStatus => "machine-authenticated control-plane request was rejected",
            Self::InvalidResponse => "machine-authenticated control-plane response was invalid",
            Self::Clock => "machine control-plane request identity could not be created",
        })
    }
}

impl std::error::Error for ShippingControlPlaneError {}

impl From<ShippingControlPlaneError> for crate::generation_reopen::GenerationReopenControlError {
    fn from(reason: ShippingControlPlaneError) -> Self {
        use crate::generation_reopen::GenerationReopenControlError as Reopen;
        match reason {
            ShippingControlPlaneError::Transport => Reopen::Transport,
            ShippingControlPlaneError::HttpServerUncertain => Reopen::ServiceTemporarilyUnavailable,
            ShippingControlPlaneError::HttpStatus
            | ShippingControlPlaneError::LaunchLeaseConflict => Reopen::HttpStatus,
            ShippingControlPlaneError::InvalidResponse => Reopen::InvalidResponse,
            ShippingControlPlaneError::Clock => Reopen::Clock,
        }
    }
}

pub struct ControlPlaneEnrollment<T> {
    transport: T,
}

impl<T> ControlPlaneEnrollment<T> {
    #[must_use]
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }
}

impl<T> SyncEnrollmentPort for ControlPlaneEnrollment<T>
where
    T: MachineHttpPort,
{
    type Error = ShippingControlPlaneError;

    fn classify_error(error: &Self::Error) -> SyncEnrollmentFailureKind {
        match error {
            ShippingControlPlaneError::LaunchLeaseConflict => {
                SyncEnrollmentFailureKind::LeaseConflict
            }
            ShippingControlPlaneError::Transport
            | ShippingControlPlaneError::HttpServerUncertain => {
                SyncEnrollmentFailureKind::ServiceUncertain
            }
            _ => SyncEnrollmentFailureKind::Other,
        }
    }

    fn redeem_claim(
        &mut self,
        claim: &ClaimUri,
        device_id: &DeviceId,
        _now: UnixMillis,
    ) -> Result<SyncEnrollment, Self::Error> {
        let correlation_id = next_correlation_id()?;
        let request = BridgeProfileLaunchRedemptionRequest::new(
            claim
                .claim_code()
                .expose_for_transport()
                .as_str()
                .to_owned(),
        );
        let mut body = serde_json::to_vec(&request).map_err(|_| Self::Error::InvalidResponse)?;
        let response = self
            .transport
            .request(
                MachineHttpMethod::PostJson,
                BRIDGE_PROFILE_LAUNCH_REDEMPTION_PATH,
                &correlation_id,
                Some(&body),
            )
            .map_err(|_| Self::Error::Transport);
        body.fill(0);
        let response = response?;
        let known_conflict = is_verified_launch_lease_conflict(&response, &correlation_id);
        if !(200..=299).contains(&response.status()) {
            // The neutral 404 may mean consumed/expired claim OR denied access.
            // Preserve only server-validated problem, HTTP status and our safe
            // correlation in local diagnostics, never raw response or claim.
            let problem =
                safe_machine_problem_code(&response, &correlation_id).unwrap_or("unrecognized");
            eprintln!(
                "bridge_control_failure stage=launch_redemption http_status={} problem={} correlation_id={}",
                response.status(),
                problem,
                correlation_id.as_str(),
            );
        }
        let response = accepted_response(response).map_err(|error| {
            if known_conflict {
                Self::Error::LaunchLeaseConflict
            } else {
                error
            }
        })?;
        let projection =
            serde_json::from_slice::<BridgeProfileLaunchRedemptionProjection>(response.body())
                .map_err(|_| Self::Error::InvalidResponse)?;

        let tenant_id =
            TenantId::parse(projection.tenant_id).map_err(|_| Self::Error::InvalidResponse)?;
        let actor_id =
            ActorId::parse(projection.actor_id).map_err(|_| Self::Error::InvalidResponse)?;
        let profile_id =
            ProfileId::parse(projection.profile_id).map_err(|_| Self::Error::InvalidResponse)?;
        let generation_id = GenerationId::parse(projection.generation_id)
            .map_err(|_| Self::Error::InvalidResponse)?;
        let returned_device =
            DeviceId::parse(projection.device_id).map_err(|_| Self::Error::InvalidResponse)?;
        let launch_intent_id = LaunchIntentId::parse(projection.launch_intent_id)
            .map_err(|_| Self::Error::InvalidResponse)?;
        if &returned_device != device_id {
            return Err(Self::Error::InvalidResponse);
        }

        Ok(SyncEnrollment::new(
            ActorContext::new(TenantScope::new(tenant_id), actor_id, correlation_id),
            profile_id,
            generation_id,
            launch_intent_id,
        ))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControlPlaneLeaseTiming {
    idle_expires_at_ms: u64,
    hard_expires_at_ms: u64,
}

impl ControlPlaneLeaseTiming {
    #[must_use]
    pub const fn idle_expires_at_ms(self) -> u64 {
        self.idle_expires_at_ms
    }

    #[must_use]
    pub const fn hard_expires_at_ms(self) -> u64 {
        self.hard_expires_at_ms
    }
}

// The same reserve protects reconnect, Save, and the final Commit window.
#[cfg(any(windows, test))]
pub(crate) fn safe_reconnect_writer_window(
    idle_expires_at_ms: u64,
    hard_expires_at_ms: u64,
    observed_at: UnixMillis,
) -> bool {
    const SAVE_RECONNECT_AUTHORITY_RESERVE_MS: u64 = 5_000;
    observed_at
        .value()
        .checked_add(SAVE_RECONNECT_AUTHORITY_RESERVE_MS)
        .is_some_and(|finish_by| finish_by < idle_expires_at_ms.min(hard_expires_at_ms))
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CoordinatorCursor {
    tenant_id: TenantId,
    profile_id: ProfileId,
    device_id: DeviceId,
    session_id: SessionId,
    epoch: u64,
    fencing_token: FencingToken,
    version: u64,
    sequence: u64,
    timing: ControlPlaneLeaseTiming,
    // One exact idempotent command may have reached DO while its HTTP reply
    // was lost. Never mint a second heartbeat key/sequence during retry.
    pending_heartbeat: Option<CoordinatorCommandRequestDto>,
    // An uncertain Release must never be replaced by another command.
    pending_release: Option<CoordinatorCommandRequestDto>,
}

/// Read-only observation of the existing DO. RecoveryRequired never
/// grants a lease: the original actor/device must still obtain a fresh claim.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ClosedOwnershipObservation {
    Free,
    RecoveryRequired,
    Blocked,
}

pub struct ControlPlaneCoordinator<T> {
    transport: T,
    cursor: Option<CoordinatorCursor>,
    // Read-only CURRENT restore shares the existing exact R2 GET/decrypt
    // owner but has no browser session, DO claim or coordinator lease.
    local_current_restore: bool,
}

impl<T> ControlPlaneCoordinator<T> {
    #[must_use]
    pub const fn new(transport: T) -> Self {
        Self {
            transport,
            cursor: None,
            local_current_restore: false,
        }
    }

    /// Same machine transport and generation reader; this mode cannot claim,
    /// heartbeat, write a successor, or inspect historical candidates.
    #[must_use]
    pub const fn for_local_current_restore(transport: T) -> Self {
        Self {
            transport,
            cursor: None,
            local_current_restore: true,
        }
    }

    pub fn runtime_timing(&self) -> Result<ControlPlaneLeaseTiming, ShippingControlPlaneError> {
        self.cursor
            .as_ref()
            .map(|cursor| cursor.timing)
            .ok_or(ShippingControlPlaneError::InvalidResponse)
    }
}

impl<T> ControlPlaneCoordinator<T>
where
    T: MachineHttpPort,
{
    fn snapshot(
        &mut self,
        actor: &ActorContext,
        profile_id: &ProfileId,
    ) -> Result<CoordinatorResponseDto, ShippingControlPlaneError> {
        let response = self
            .transport
            .request(
                MachineHttpMethod::Get,
                &coordinator_path(actor.tenant_scope().tenant_id(), profile_id),
                actor.correlation_id(),
                None,
            )
            .map_err(|_| ShippingControlPlaneError::Transport)?;
        decode_coordinator_response(response)
    }

    #[cfg(windows)]
    pub(crate) fn observe_closed_ownership(
        &mut self,
        actor: &ActorContext,
        profile_id: &ProfileId,
    ) -> Result<ClosedOwnershipObservation, ShippingControlPlaneError> {
        let response = self.snapshot(actor, profile_id)?;
        classify_closed_ownership(&response, actor.tenant_scope().tenant_id(), profile_id)
    }

    /// An idempotency replay confirms a historical command result, NOT
    /// current writer ownership. Read the current authoritative DO state
    /// before treating a lost heartbeat reply as renewed authority.
    fn prove_replayed_heartbeat_is_still_current(
        &mut self,
        cursor: &CoordinatorCursor,
        accepted: &CoordinatorResponseDto,
    ) -> Result<(), ShippingControlPlaneError> {
        let correlation_id = next_correlation_id()?;
        let reply = self
            .transport
            .request(
                MachineHttpMethod::Get,
                &coordinator_path(&cursor.tenant_id, &cursor.profile_id),
                &correlation_id,
                None,
            )
            .map_err(|_| ShippingControlPlaneError::Transport)?;
        let fresh = decode_coordinator_response(reply)?;
        if fresh.outcome != CoordinatorOutcomeDto::Snapshot
            || !fresh.replayed
            || fresh.version != accepted.version
            || fresh.sequence != accepted.sequence
            || fresh.projection.status != CoordinatorStatusDto::Active
            || fresh.projection.tenant_id != cursor.tenant_id.as_str()
            || fresh.projection.profile_id != cursor.profile_id.as_str()
            || fresh.projection.version != accepted.version
            || fresh.projection.sequence != accepted.sequence
            || fresh.projection.active_session_id.as_deref() != Some(cursor.session_id.as_str())
            || fresh.projection.active_device_id.as_deref() != Some(cursor.device_id.as_str())
            || fresh.projection.active_epoch != Some(cursor.epoch)
            || fresh.epoch != fresh.projection.active_epoch
            || fresh.fencing_token.is_some()
            || fresh.projection.idle_expires_at_ms != accepted.projection.idle_expires_at_ms
            || fresh.projection.hard_expires_at_ms != accepted.projection.hard_expires_at_ms
            || fresh.projection.native_activity != accepted.projection.native_activity
        {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        Ok(())
    }

    fn command(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        request: &CoordinatorCommandRequestDto,
    ) -> Result<CoordinatorResponseDto, ShippingControlPlaneError> {
        let correlation_id = next_correlation_id()?;
        let mut body =
            serde_json::to_vec(request).map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        let response = self
            .transport
            .request(
                MachineHttpMethod::PostJson,
                &coordinator_path(tenant_id, profile_id),
                &correlation_id,
                Some(&body),
            )
            .map_err(|_| ShippingControlPlaneError::Transport);
        body.fill(0);
        decode_coordinator_response(response?)
    }

    fn release_lease(
        &mut self,
        lease: &ProfileLease,
        disposition: CoordinatorReleaseDispositionDto,
    ) -> Result<(), ShippingControlPlaneError> {
        // Resolve an unknown Renew before constructing a different command
        // with the same sequence.
        let pending_heartbeat = self
            .cursor
            .as_ref()
            .filter(|value| cursor_matches_lease(value, lease))
            .ok_or(ShippingControlPlaneError::InvalidResponse)?
            .pending_heartbeat
            .is_some();
        if pending_heartbeat {
            self.heartbeat_lease(lease)?;
        }
        let cursor = self
            .cursor
            .as_ref()
            .filter(|value| cursor_matches_lease(value, lease))
            .cloned()
            .ok_or(ShippingControlPlaneError::InvalidResponse)?;
        let replaying = cursor.pending_release.is_some();
        let request = if let Some(request) = cursor.pending_release.clone() {
            if !matches!(
                &request.command,
                CoordinatorCommandDto::Release {
                    disposition: original, ..
                } if *original == disposition
            ) {
                return Err(ShippingControlPlaneError::InvalidResponse);
            }
            request
        } else {
            let sequence = cursor
                .sequence
                .checked_add(1)
                .ok_or(ShippingControlPlaneError::InvalidResponse)?;
            CoordinatorCommandRequestDto {
                idempotency_key: next_idempotency_key()?.as_str().to_owned(),
                sequence,
                expected_version: cursor.version,
                command: CoordinatorCommandDto::Release {
                    session_id: cursor.session_id.as_str().to_owned(),
                    epoch: cursor.epoch,
                    fencing_token: cursor.fencing_token.as_str().to_owned(),
                    disposition,
                },
            }
        };
        // A syntactically valid but contradictory 2xx reply can also follow
        // a real Release. Record the exact command before any network effect
        // and retire it only after the response passes the full proof below.
        self.cursor
            .as_mut()
            .ok_or(ShippingControlPlaneError::InvalidResponse)?
            .pending_release = Some(request.clone());
        let (response, retried) =
            match self.command(&cursor.tenant_id, &cursor.profile_id, &request) {
                Ok(response) => (response, replaying),
                Err(
                    ShippingControlPlaneError::Transport
                    | ShippingControlPlaneError::HttpServerUncertain
                    | ShippingControlPlaneError::InvalidResponse,
                ) => {
                    // Retain the identity even if the bounded replay fails.
                    (
                        self.command(&cursor.tenant_id, &cursor.profile_id, &request)?,
                        true,
                    )
                }
                Err(error) => return Err(error),
            };
        validate_released_response(&response, &cursor, request.sequence, disposition, retried)?;
        self.cursor = None;
        Ok(())
    }

    /// Resolve only the retained closed owner's exact authority after a
    /// transport interruption. A readback is not a new writer grant.
    #[cfg(any(windows, test))]
    fn reconcile_closed_lease(
        &mut self,
        actor: &ActorContext,
        lease: &ProfileLease,
    ) -> Result<(), ShippingControlPlaneError> {
        let cursor = self
            .cursor
            .as_ref()
            .filter(|cursor| cursor_matches_lease(cursor, lease))
            .cloned()
            .ok_or(ShippingControlPlaneError::InvalidResponse)?;
        if actor.tenant_scope().tenant_id() != &cursor.tenant_id {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let snapshot = self.snapshot(actor, &cursor.profile_id)?;
        if Self::closed_cursor_already_released(&cursor, &snapshot)? {
            self.cursor = None;
            return Ok(());
        }
        let projection = &snapshot.projection;
        if !matches!(
            projection.status,
            CoordinatorStatusDto::Active | CoordinatorStatusDto::Draining
        ) || projection.active_session_id.as_deref() != Some(cursor.session_id.as_str())
            || projection.active_device_id.as_deref() != Some(cursor.device_id.as_str())
            || projection.active_epoch != Some(cursor.epoch)
            || projection.pending_launch_intent_id.is_some()
            || projection.pending_intent_expires_at_ms.is_some()
        {
            return Err(ShippingControlPlaneError::LaunchLeaseConflict);
        }
        // Never replace an uncertain Clean Release with an Uncertain one.
        // release_lease also resolves any exact pending Renew first.
        let disposition = match cursor
            .pending_release
            .as_ref()
            .map(|request| &request.command)
        {
            Some(CoordinatorCommandDto::Release { disposition, .. }) => *disposition,
            None => CoordinatorReleaseDispositionDto::Uncertain,
            Some(_) => return Err(ShippingControlPlaneError::InvalidResponse),
        };
        match self.release_lease(lease, disposition) {
            Ok(()) => Ok(()),
            Err(error) => {
                // Expiry or a lost Release acknowledgement may win the race.
                // Accept only fresh no-owner authority; never retry a refusal
                // as a new command or adopt a foreign writer.
                let fresh = self.snapshot(actor, &cursor.profile_id)?;
                if Self::closed_cursor_already_released(&cursor, &fresh)? {
                    self.cursor = None;
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
    }

    #[cfg(any(windows, test))]
    fn closed_cursor_already_released(
        cursor: &CoordinatorCursor,
        snapshot: &CoordinatorResponseDto,
    ) -> Result<bool, ShippingControlPlaneError> {
        let observation =
            classify_closed_ownership(snapshot, &cursor.tenant_id, &cursor.profile_id)?;
        if snapshot.version < cursor.version || snapshot.sequence < cursor.sequence {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let released = matches!(
            observation,
            ClosedOwnershipObservation::Free | ClosedOwnershipObservation::RecoveryRequired
        );
        // A no-owner state must be newer than the already confirmed active
        // cursor. A contradictory same-revision reply cannot retire it.
        if released
            && (snapshot.version == cursor.version
                || snapshot.sequence == cursor.sequence
                || snapshot.projection.next_epoch <= cursor.epoch)
        {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        Ok(released)
    }

    fn exact_reopen_cursor(
        &self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
    ) -> Result<CoordinatorCursor, ShippingControlPlaneError> {
        self.cursor
            .as_ref()
            .filter(|cursor| {
                cursor.tenant_id == *tenant_id
                    && cursor.profile_id == *profile_id
                    && cursor.epoch != 0
            })
            .cloned()
            .ok_or(ShippingControlPlaneError::InvalidResponse)
    }
}

impl<T> ProfileCoordinatorPort for ControlPlaneCoordinator<T>
where
    T: MachineHttpPort,
{
    type Error = ShippingControlPlaneError;

    fn claim_launch_intent(
        &mut self,
        actor: &ActorContext,
        profile_id: &ProfileId,
        device_id: &DeviceId,
        launch_intent_id: &LaunchIntentId,
    ) -> Result<ProfileLease, Self::Error> {
        if self.local_current_restore || self.cursor.is_some() {
            return Err(Self::Error::InvalidResponse);
        }
        let snapshot = self.snapshot(actor, profile_id)?;
        validate_snapshot(&snapshot, actor.tenant_scope().tenant_id(), profile_id)?;
        let session_id = next_session_id()?;
        let sequence = snapshot
            .sequence
            .checked_add(1)
            .ok_or(Self::Error::InvalidResponse)?;
        let request = CoordinatorCommandRequestDto {
            idempotency_key: next_idempotency_key()?.as_str().to_owned(),
            sequence,
            expected_version: snapshot.version,
            command: CoordinatorCommandDto::Claim {
                launch_intent_id: launch_intent_id.as_str().to_owned(),
                device_id: device_id.as_str().to_owned(),
                session_id: session_id.as_str().to_owned(),
            },
        };
        let response = self.command(actor.tenant_scope().tenant_id(), profile_id, &request)?;
        let (epoch, timing) = validate_active_projection(
            &response,
            CoordinatorOutcomeDto::LeaseClaimed,
            actor.tenant_scope().tenant_id(),
            profile_id,
            device_id,
            &session_id,
            sequence,
            false,
        )?;
        if response.epoch != Some(epoch) {
            return Err(Self::Error::InvalidResponse);
        }
        let fencing_token = response
            .fencing_token
            .as_ref()
            .ok_or(Self::Error::InvalidResponse)
            .and_then(|value| {
                FencingToken::parse(value.clone()).map_err(|_| Self::Error::InvalidResponse)
            })?;
        let lease = ProfileLease::issue(
            actor.tenant_scope().tenant_id().clone(),
            profile_id.clone(),
            session_id.clone(),
            device_id.clone(),
            epoch,
            fencing_token.clone(),
        )
        .map_err(|_| Self::Error::InvalidResponse)?;
        self.cursor = Some(CoordinatorCursor {
            tenant_id: actor.tenant_scope().tenant_id().clone(),
            profile_id: profile_id.clone(),
            device_id: device_id.clone(),
            session_id,
            epoch,
            fencing_token,
            version: response.version,
            sequence: response.sequence,
            timing,
            pending_heartbeat: None,
            pending_release: None,
        });
        Ok(lease)
    }

    fn close_lease(&mut self, lease: &ProfileLease) -> Result<(), Self::Error> {
        self.release_lease(lease, CoordinatorReleaseDispositionDto::Uncertain)
    }

    fn close_without_browser_use(&mut self, lease: &ProfileLease) -> Result<(), Self::Error> {
        // Same exact cursor/version/sequence/session/epoch/fence checks as all releases.
        // The operator may call this only after local no-writer and lock-release proof.
        self.release_lease(lease, CoordinatorReleaseDispositionDto::Clean)
    }

    fn close_confirmed_save(&mut self, lease: &ProfileLease) -> Result<(), Self::Error> {
        self.release_lease(lease, CoordinatorReleaseDispositionDto::Clean)
    }

    fn close_verified_historical_probe(&mut self, lease: &ProfileLease) -> Result<(), Self::Error> {
        // This typed call is made only after the original CURRENT local
        // bytes were never opened as a writer, the independent historical
        // Camoufox was observed and cleanly stopped, post-launch D1/R2
        // reauthorization passed and both native locks were released.
        self.release_lease(lease, CoordinatorReleaseDispositionDto::Clean)
    }
}

impl<T> ControlPlaneCoordinator<T>
where
    T: MachineHttpPort,
{
    fn renew_native_lease(
        &mut self,
        lease: &ProfileLease,
        native_activity: Option<CoordinatorNativeActivityDto>,
    ) -> Result<(), ShippingControlPlaneError> {
        let cursor = self
            .cursor
            .as_ref()
            .filter(|value| cursor_matches_lease(value, lease))
            .cloned()
            .ok_or(ShippingControlPlaneError::InvalidResponse)?;
        if cursor.pending_release.is_some() {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let pending = cursor.pending_heartbeat.is_some();
        let request = if let Some(unknown) = cursor.pending_heartbeat.clone() {
            unknown
        } else {
            let sequence = cursor
                .sequence
                .checked_add(1)
                .ok_or(ShippingControlPlaneError::InvalidResponse)?;
            CoordinatorCommandRequestDto {
                idempotency_key: next_idempotency_key()?.as_str().to_owned(),
                sequence,
                expected_version: cursor.version,
                command: CoordinatorCommandDto::RenewLease {
                    session_id: cursor.session_id.as_str().to_owned(),
                    epoch: cursor.epoch,
                    fencing_token: cursor.fencing_token.as_str().to_owned(),
                    native_activity,
                },
            }
        };
        // Keep the exact activity, key and sequence before the network effect.
        // A contradictory or malformed success may also follow an applied Renew.
        self.cursor
            .as_mut()
            .ok_or(ShippingControlPlaneError::InvalidResponse)?
            .pending_heartbeat = Some(request.clone());
        let response = match self.command(&cursor.tenant_id, &cursor.profile_id, &request) {
            Ok(response) => response,
            Err(error) => {
                if error == ShippingControlPlaneError::HttpStatus {
                    self.cursor
                        .as_mut()
                        .ok_or(ShippingControlPlaneError::InvalidResponse)?
                        .pending_heartbeat = None;
                }
                return Err(error);
            }
        };
        let CoordinatorCommandDto::RenewLease {
            native_activity, ..
        } = &request.command
        else {
            return Err(ShippingControlPlaneError::InvalidResponse);
        };
        if response.projection.native_activity != *native_activity {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let (epoch, timing) = validate_active_projection(
            &response,
            CoordinatorOutcomeDto::HeartbeatAccepted,
            &cursor.tenant_id,
            &cursor.profile_id,
            &cursor.device_id,
            &cursor.session_id,
            request.sequence,
            pending,
        )?;
        if epoch != cursor.epoch
            || response.epoch.is_some_and(|value| value != cursor.epoch)
            || response
                .fencing_token
                .as_deref()
                .is_some_and(|value| value != cursor.fencing_token.as_str())
        {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        if pending && response.replayed {
            self.prove_replayed_heartbeat_is_still_current(&cursor, &response)?;
        }
        let current = self
            .cursor
            .as_mut()
            .ok_or(ShippingControlPlaneError::InvalidResponse)?;
        current.version = response.version;
        current.sequence = response.sequence;
        current.timing = timing;
        current.pending_heartbeat = None;
        Ok(())
    }
}

impl<T> ProfileCoordinatorRuntimePort for ControlPlaneCoordinator<T>
where
    T: MachineHttpPort,
{
    fn heartbeat_lease(&mut self, lease: &ProfileLease) -> Result<(), Self::Error> {
        self.renew_native_lease(lease, None)
    }

    fn heartbeat_transport_uncertain(&self, error: &Self::Error) -> bool {
        matches!(
            error,
            ShippingControlPlaneError::Transport | ShippingControlPlaneError::HttpServerUncertain
        )
    }
}

impl<T> GenerationWriteAdmissionPort for ControlPlaneCoordinator<T>
where
    T: MachineHttpPort,
{
    type Error = ShippingControlPlaneError;

    fn classify_error(error: &Self::Error) -> WriteAdmissionFailure {
        match error {
            ShippingControlPlaneError::Transport => WriteAdmissionFailure::Transport,
            ShippingControlPlaneError::HttpServerUncertain => {
                WriteAdmissionFailure::ServerUncertain
            }
            ShippingControlPlaneError::HttpStatus
            | ShippingControlPlaneError::LaunchLeaseConflict => WriteAdmissionFailure::Rejected,
            ShippingControlPlaneError::InvalidResponse | ShippingControlPlaneError::Clock => {
                WriteAdmissionFailure::Unavailable
            }
        }
    }

    fn admit_write(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        base_generation_id: &GenerationId,
        generation_id: &GenerationId,
        plaintext_digest: [u8; 32],
    ) -> Result<GenerationWriteAdmission, Self::Error> {
        if base_generation_id == generation_id {
            return Err(Self::Error::InvalidResponse);
        }
        let cursor = self
            .cursor
            .as_ref()
            .filter(|cursor| cursor.tenant_id == *tenant_id && cursor.profile_id == *profile_id)
            .cloned()
            .ok_or(Self::Error::InvalidResponse)?;
        let request = BridgeGenerationWriteAdmissionRequest::new(
            base_generation_id.as_str(),
            generation_id.as_str(),
            encode_lower_hex(&plaintext_digest),
            cursor.session_id.as_str(),
            cursor.fencing_token.as_str(),
            cursor.epoch,
        );
        let mut body = serde_json::to_vec(&request).map_err(|_| Self::Error::InvalidResponse)?;
        let correlation_id = next_correlation_id()?;
        let response = self
            .transport
            .request(
                MachineHttpMethod::PostJson,
                &generation_write_admission_path(tenant_id, profile_id),
                &correlation_id,
                Some(&body),
            )
            .map_err(|_| Self::Error::Transport);
        body.fill(0);
        write_admission_from_response(response?)
    }
}

impl<T> ControlPlaneCoordinator<T>
where
    T: MachineHttpPort,
{
    /// Admit only the same device's independently cold-restored, byte-equal
    /// CURRENT. The server re-proves authority and freezes one predecessor;
    /// its existing scheduled R2 owner performs any eventual exact deletion.
    pub fn admit_cold_current_retirement(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        current: &GenerationId,
        version: u64,
        metadata_prelude: &[u8],
        native_sha256: [u8; 32],
    ) -> Result<bool, ShippingControlPlaneError> {
        if !self.local_current_restore
            || version == 0
            || metadata_prelude.is_empty()
            || metadata_prelude.len() > MAX_GENERATION_METADATA_PRELUDE_BYTES
        {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let inspected = inspect_generation_metadata_prelude(metadata_prelude)
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        if inspected.prelude_bytes() != metadata_prelude.len()
            || inspected.metadata().tenant_id() != tenant_id
            || inspected.metadata().profile_id() != profile_id
            || inspected.metadata().generation_id() != current
            || inspected.metadata().object_key()
                != canonical_generation_object_key(tenant_id, profile_id, current)
            || encode_lower_hex(&inspected.metadata().plaintext_digest().bytes())
                != encode_lower_hex(&native_sha256)
        {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let request = BridgeCurrentColdRetirementRequest {
            current_generation_id: current.as_str().to_owned(),
            expected_profile_version: version,
            metadata_prelude_hex: encode_lower_hex(metadata_prelude),
            restored_native_sha256: encode_lower_hex(&native_sha256),
        };
        let body =
            serde_json::to_vec(&request).map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        let response = self
            .transport
            .request(
                MachineHttpMethod::PostJson,
                &generation_reopen_path(
                    tenant_id,
                    profile_id,
                    BRIDGE_PROFILE_CURRENT_COLD_RETIREMENT_PATH_TEMPLATE,
                ),
                &next_correlation_id()?,
                Some(&body),
            )
            .map_err(|_| ShippingControlPlaneError::Transport)?;
        let response = accepted_response(response)?;
        let result = serde_json::from_slice::<BridgeCurrentColdRetirementResponse>(response.body())
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        Ok(result.admitted)
    }

    fn download_reopen_for_purpose(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        historical: bool,
    ) -> Result<GenerationDownloadCapability, ShippingControlPlaneError> {
        let request = if self.local_current_restore {
            if historical {
                return Err(ShippingControlPlaneError::InvalidResponse);
            }
            BridgeGenerationDownloadCapabilityRequest::local_restore()
        } else {
            let cursor = self.exact_reopen_cursor(tenant_id, profile_id)?;
            BridgeGenerationDownloadCapabilityRequest::new(
                cursor.session_id.as_str(),
                cursor.fencing_token.as_str(),
                cursor.epoch,
            )
        };
        let mut body =
            serde_json::to_vec(&request).map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        let correlation_id = next_correlation_id()?;
        let response = self
            .transport
            .request(
                MachineHttpMethod::PostJson,
                &generation_reopen_path(
                    tenant_id,
                    profile_id,
                    if historical {
                        BRIDGE_PROFILE_GENERATION_PREDECESSOR_DOWNLOAD_PATH_TEMPLATE
                    } else {
                        BRIDGE_PROFILE_GENERATION_DOWNLOAD_CAPABILITY_PATH_TEMPLATE
                    },
                ),
                &correlation_id,
                Some(&body),
            )
            .map_err(|_| ShippingControlPlaneError::Transport);
        body.fill(0);
        let mut response = decode_reopen_download_capability_response(response?, &correlation_id)?;

        if response.method() != "GET"
            || response.container_bytes() == 0
            // Signed descriptor may describe a 608 MiB streamed BPGC.
            // The legacy Vec downloader independently stays limited to
            // MAX_GENERATION_CONTAINER_BYTES until a verified streaming
            // reopen path has been selected.
            || response.container_bytes() > MAX_STREAM_CONTAINER_BYTES
            || response.expires_seconds() == 0
            || response.expires_seconds() > GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS
        {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let generation_id = GenerationId::parse(response.generation_id().to_owned())
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        let canonical_key = canonical_generation_object_key(tenant_id, profile_id, &generation_id);
        if response.object_key() != canonical_key || !valid_signed_r2_get_url(response.url()) {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let metadata_digest = decode_lower_hex::<32>(response.metadata_digest())
            .ok_or(ShippingControlPlaneError::InvalidResponse)?;
        let container_digest = decode_lower_hex::<32>(response.container_digest())
            .ok_or(ShippingControlPlaneError::InvalidResponse)?;
        let container_bytes = response.container_bytes();
        let expires_seconds = response.expires_seconds();
        let signed_url = response.take_url();

        Ok(GenerationDownloadCapability::new(
            generation_id,
            canonical_key,
            metadata_digest,
            container_digest,
            container_bytes,
            signed_url,
            expires_seconds,
        ))
    }
}

impl<T> GenerationReopenControlPort for ControlPlaneCoordinator<T>
where
    T: MachineHttpPort,
{
    type Error = ShippingControlPlaneError;

    fn download_capability(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
    ) -> Result<GenerationDownloadCapability, Self::Error> {
        self.download_reopen_for_purpose(tenant_id, profile_id, false)
    }

    fn verified_predecessor_capability(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
    ) -> Result<Option<GenerationDownloadCapability>, Self::Error> {
        self.download_reopen_for_purpose(tenant_id, profile_id, true)
            .map(Some)
    }

    fn certify_verified_predecessor_working(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        current: &GenerationId,
        historical: &GenerationId,
        opening_prelude: &[u8],
        runtime_inventory_sha256: &str,
        native_snapshot_sha256: &str,
        native_browser_witness_sha256: &str,
    ) -> Result<bool, Self::Error> {
        let cursor = self.exact_reopen_cursor(tenant_id, profile_id)?;
        if current == historical
            || opening_prelude.is_empty()
            || opening_prelude.len() > MAX_GENERATION_METADATA_PRELUDE_BYTES
            || !is_lower_sha256(runtime_inventory_sha256)
            || !is_lower_sha256(native_snapshot_sha256)
            || !is_lower_sha256(native_browser_witness_sha256)
        {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let inspected = inspect_generation_metadata_prelude(opening_prelude)
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        if inspected.prelude_bytes() != opening_prelude.len()
            || inspected.metadata().generation_id() != historical
            || inspected.metadata().tenant_id() != tenant_id
            || inspected.metadata().profile_id() != profile_id
        {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        let request = BridgeGenerationWorkingProofRequest::new(
            current.as_str(),
            historical.as_str(),
            encode_lower_hex(opening_prelude),
            runtime_inventory_sha256,
            native_snapshot_sha256,
            native_browser_witness_sha256,
            cursor.session_id.as_str(),
            cursor.fencing_token.as_str(),
            cursor.epoch,
        );
        let body =
            serde_json::to_vec(&request).map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        let response = self
            .transport
            .request(
                MachineHttpMethod::PostJson,
                &generation_reopen_path(
                    tenant_id,
                    profile_id,
                    BRIDGE_PROFILE_GENERATION_WORKING_PROOF_PATH_TEMPLATE,
                ),
                &next_correlation_id()?,
                Some(&body),
            )
            .map_err(|_| ShippingControlPlaneError::Transport)?;
        let response = accepted_response(response)?;
        let reply = serde_json::from_slice::<serde_json::Value>(response.body())
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        Ok(reply.get("confirmed").and_then(serde_json::Value::as_bool) == Some(true))
    }
}

/// Session-scoped synchronized access to the ONE coordinator cursor. The
/// shipping close path may run a heartbeat while native encryption or R2 PUT
/// blocks the foreground thread. All command sequence/idempotency updates,
/// including release, still pass through this single coordinator instance.
/// This is not a second lease, coordinator, or persisted recovery state.
#[cfg(any(windows, test))]
pub struct SharedControlPlaneCoordinator<T> {
    inner: std::sync::Arc<std::sync::Mutex<ControlPlaneCoordinator<T>>>,
}

#[cfg(any(windows, test))]
impl<T> Clone for SharedControlPlaneCoordinator<T> {
    fn clone(&self) -> Self {
        Self {
            inner: std::sync::Arc::clone(&self.inner),
        }
    }
}

#[cfg(any(windows, test))]
impl<T> SharedControlPlaneCoordinator<T> {
    #[must_use]
    pub fn new(inner: ControlPlaneCoordinator<T>) -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::Mutex::new(inner)),
        }
    }
}

#[cfg(any(windows, test))]
impl<T: MachineHttpPort> SharedControlPlaneCoordinator<T> {
    /// READY Commit freezes the server's coordinator sequence. Hold the
    /// existing cursor owner only across Commit and exact read-only observation;
    /// long snapshot and R2 transfer still permit the normal heartbeat.
    pub(crate) fn with_successor_commit(
        &self,
        lease: &ProfileLease,
        commit: impl FnOnce() -> Result<(), ShippingControlPlaneError>,
    ) -> Result<(), ShippingControlPlaneError> {
        let locked = self
            .inner
            .lock()
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?;
        let cursor = locked
            .cursor
            .as_ref()
            .filter(|cursor| cursor_matches_lease(cursor, lease))
            .ok_or(ShippingControlPlaneError::InvalidResponse)?;
        if cursor.pending_heartbeat.is_some() || cursor.pending_release.is_some() {
            return Err(ShippingControlPlaneError::HttpServerUncertain);
        }
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ShippingControlPlaneError::Clock)?
            .as_millis();
        let observed_at =
            UnixMillis::new(u64::try_from(millis).map_err(|_| ShippingControlPlaneError::Clock)?);
        if !safe_reconnect_writer_window(
            cursor.timing.idle_expires_at_ms(),
            cursor.timing.hard_expires_at_ms(),
            observed_at,
        ) {
            return Err(ShippingControlPlaneError::HttpServerUncertain);
        }
        let result = commit();
        drop(locked);
        result
    }

    #[cfg(test)]
    pub(crate) fn test_with_lease(transport: T, lease: &ProfileLease) -> Self {
        Self::new(ControlPlaneCoordinator {
            transport,
            local_current_restore: false,
            cursor: Some(CoordinatorCursor {
                tenant_id: lease.tenant_id().clone(),
                profile_id: lease.profile_id().clone(),
                device_id: lease.device_id().clone(),
                session_id: lease.session_id().clone(),
                epoch: lease.epoch(),
                fencing_token: lease.fencing_token().clone(),
                version: 1,
                sequence: 0,
                timing: ControlPlaneLeaseTiming {
                    idle_expires_at_ms: u64::MAX,
                    hard_expires_at_ms: u64::MAX,
                },
                pending_heartbeat: None,
                pending_release: None,
            }),
        })
    }

    #[cfg(windows)]
    pub(crate) fn reconcile_closed_lease(
        &self,
        actor: &ActorContext,
        lease: &ProfileLease,
    ) -> Result<(), ShippingControlPlaneError> {
        self.inner
            .lock()
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?
            .reconcile_closed_lease(actor, lease)
    }

    #[cfg(windows)]
    pub(crate) fn renew_native_lease(
        &self,
        lease: &ProfileLease,
        native_activity: Option<CoordinatorNativeActivityDto>,
    ) -> Result<(), ShippingControlPlaneError> {
        self.inner
            .lock()
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?
            .renew_native_lease(lease, native_activity)
    }

    pub fn runtime_timing(&self) -> Result<ControlPlaneLeaseTiming, ShippingControlPlaneError> {
        self.inner
            .lock()
            .map_err(|_| ShippingControlPlaneError::InvalidResponse)?
            .runtime_timing()
    }
}

#[cfg(any(windows, test))]
impl<T: MachineHttpPort> ProfileCoordinatorPort for SharedControlPlaneCoordinator<T> {
    type Error = ShippingControlPlaneError;

    fn claim_launch_intent(
        &mut self,
        actor: &ActorContext,
        profile_id: &ProfileId,
        device_id: &DeviceId,
        launch_intent_id: &LaunchIntentId,
    ) -> Result<ProfileLease, Self::Error> {
        self.inner
            .lock()
            .map_err(|_| Self::Error::InvalidResponse)?
            .claim_launch_intent(actor, profile_id, device_id, launch_intent_id)
    }

    fn close_lease(&mut self, lease: &ProfileLease) -> Result<(), Self::Error> {
        self.inner
            .lock()
            .map_err(|_| Self::Error::InvalidResponse)?
            .close_lease(lease)
    }

    fn close_without_browser_use(&mut self, lease: &ProfileLease) -> Result<(), Self::Error> {
        self.inner
            .lock()
            .map_err(|_| Self::Error::InvalidResponse)?
            .close_without_browser_use(lease)
    }

    fn close_confirmed_save(&mut self, lease: &ProfileLease) -> Result<(), Self::Error> {
        self.inner
            .lock()
            .map_err(|_| Self::Error::InvalidResponse)?
            .close_confirmed_save(lease)
    }

    fn close_verified_historical_probe(&mut self, lease: &ProfileLease) -> Result<(), Self::Error> {
        self.inner
            .lock()
            .map_err(|_| Self::Error::InvalidResponse)?
            .close_verified_historical_probe(lease)
    }
}

#[cfg(any(windows, test))]
impl<T: MachineHttpPort> ProfileCoordinatorRuntimePort for SharedControlPlaneCoordinator<T> {
    fn heartbeat_lease(&mut self, lease: &ProfileLease) -> Result<(), Self::Error> {
        self.inner
            .lock()
            .map_err(|_| Self::Error::InvalidResponse)?
            .heartbeat_lease(lease)
    }

    fn heartbeat_transport_uncertain(&self, error: &Self::Error) -> bool {
        matches!(
            error,
            ShippingControlPlaneError::Transport | ShippingControlPlaneError::HttpServerUncertain
        )
    }
}

#[cfg(any(windows, test))]
impl<T: MachineHttpPort> GenerationWriteAdmissionPort for SharedControlPlaneCoordinator<T> {
    type Error = ShippingControlPlaneError;

    fn classify_error(error: &Self::Error) -> WriteAdmissionFailure {
        <ControlPlaneCoordinator<T> as GenerationWriteAdmissionPort>::classify_error(error)
    }

    fn admit_write(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        base_generation_id: &GenerationId,
        generation_id: &GenerationId,
        plaintext_digest: [u8; 32],
    ) -> Result<GenerationWriteAdmission, Self::Error> {
        self.inner
            .lock()
            .map_err(|_| Self::Error::InvalidResponse)?
            .admit_write(
                tenant_id,
                profile_id,
                base_generation_id,
                generation_id,
                plaintext_digest,
            )
    }
}

#[cfg(any(windows, test))]
impl<T: MachineHttpPort> GenerationReopenControlPort for SharedControlPlaneCoordinator<T> {
    type Error = ShippingControlPlaneError;

    fn download_capability(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
    ) -> Result<GenerationDownloadCapability, Self::Error> {
        self.inner
            .lock()
            .map_err(|_| Self::Error::InvalidResponse)?
            .download_capability(tenant_id, profile_id)
    }

    fn verified_predecessor_capability(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
    ) -> Result<Option<GenerationDownloadCapability>, Self::Error> {
        self.inner
            .lock()
            .map_err(|_| Self::Error::InvalidResponse)?
            .verified_predecessor_capability(tenant_id, profile_id)
    }

    fn certify_verified_predecessor_working(
        &mut self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        current: &GenerationId,
        historical: &GenerationId,
        opening_prelude: &[u8],
        runtime_inventory_sha256: &str,
        native_snapshot_sha256: &str,
        native_browser_witness_sha256: &str,
    ) -> Result<bool, Self::Error> {
        self.inner
            .lock()
            .map_err(|_| Self::Error::InvalidResponse)?
            .certify_verified_predecessor_working(
                tenant_id,
                profile_id,
                current,
                historical,
                opening_prelude,
                runtime_inventory_sha256,
                native_snapshot_sha256,
                native_browser_witness_sha256,
            )
    }
}

fn decode_write_admission_response(
    mut response: MachineHttpResponse,
) -> Result<BridgeGenerationWriteAdmissionResponse, ShippingControlPlaneError> {
    if !(200..=299).contains(&response.status()) {
        // A 408, throttle or 5xx from this state-changing sealing endpoint
        // cannot prove the material request had no effect. Do not pretend it
        // was an explicit ACL denial or retry on the old fencing token.
        let cause = if matches!(response.status(), 408 | 429 | 500..=599) {
            ShippingControlPlaneError::HttpServerUncertain
        } else {
            ShippingControlPlaneError::HttpStatus
        };
        response.body.fill(0);
        return Err(cause);
    }
    if response.body.len() > MAX_SEALING_MATERIAL_RESPONSE_BYTES {
        response.body.fill(0);
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    let decoded = serde_json::from_slice::<BridgeGenerationWriteAdmissionResponse>(&response.body);
    response.body.fill(0);
    decoded.map_err(|_| ShippingControlPlaneError::InvalidResponse)
}

/// Only a bounded, recognized problem code matching this request is safe for installed
/// diagnostic logs. Never emit an opaque server body, signed URL, or unvalidated text.
pub(crate) fn safe_machine_problem_code(
    response: &MachineHttpResponse,
    request_correlation_id: &CorrelationId,
) -> Option<&'static str> {
    if response.body().len() > 2048 {
        return None;
    }
    let problem: ProblemPayload = serde_json::from_slice(response.body()).ok()?;
    if problem.status != response.status()
        || problem.correlation_id != request_correlation_id.as_str()
    {
        return None;
    }
    let code = match problem.code.as_str() {
        "not_found" => "not_found",
        "forbidden" => "forbidden",
        "invalid_request" => "invalid_request",
        "invalid_state" => "invalid_state",
        "generation_not_verified" => "generation_not_verified",
        "version_conflict" => "version_conflict",
        "lease_conflict" => "lease_conflict",
        "replay_rejected" => "replay_rejected",
        "dependency_unavailable" => "dependency_unavailable",
        "integrity_failure" => "integrity_failure",
        "internal_failure" => "internal_failure",
        "conflict" => "conflict",
        _ => return None,
    };
    (problem.problem_type == problem_type_for_code(code)).then_some(code)
}

// Reading a generation never grants a new lease, claim or retry permission.
// Temporary HTTP failures must not be reported as an ACL refusal.
fn is_verified_launch_lease_conflict(
    response: &MachineHttpResponse,
    correlation_id: &CorrelationId,
) -> bool {
    response.status() == 409
        && safe_machine_problem_code(response, correlation_id) == Some("lease_conflict")
}

fn classify_read_only_reopen_http_status(status: u16) -> ShippingControlPlaneError {
    if matches!(status, 408 | 429 | 500..=599) {
        ShippingControlPlaneError::HttpServerUncertain
    } else {
        ShippingControlPlaneError::HttpStatus
    }
}

fn decode_reopen_download_capability_response(
    mut response: MachineHttpResponse,
    request_correlation_id: &CorrelationId,
) -> Result<BridgeGenerationDownloadCapabilityResponse, ShippingControlPlaneError> {
    if !(200..=299).contains(&response.status()) {
        let code =
            safe_machine_problem_code(&response, request_correlation_id).unwrap_or("unclassified");
        // Safe witness for the operator's existing terminal stream only. The body (potential
        // secrets/URLs/untrusted text) is never logged, and still zeroized before returning.
        eprintln!(
            "BRIDGE_REOPEN_DOWNLOAD_REFUSAL status={} code={} correlation={}",
            response.status(),
            code,
            request_correlation_id.as_str()
        );
        let reason = classify_read_only_reopen_http_status(response.status());
        response.body.fill(0);
        return Err(reason);
    }
    if response.body.is_empty()
        || response.body.len() > MAX_REOPEN_DOWNLOAD_CAPABILITY_RESPONSE_BYTES
    {
        response.body.fill(0);
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    let decoded =
        serde_json::from_slice::<BridgeGenerationDownloadCapabilityResponse>(&response.body);
    response.body.fill(0);
    decoded.map_err(|_| ShippingControlPlaneError::InvalidResponse)
}

fn decode_lower_hex<const N: usize>(value: &str) -> Option<[u8; N]> {
    if value.len() != N.saturating_mul(2) {
        return None;
    }
    let bytes = value.as_bytes();
    let mut decoded = [0_u8; N];
    for (index, output) in decoded.iter_mut().enumerate() {
        let high = lower_hex_nibble(bytes[index * 2])?;
        let low = lower_hex_nibble(bytes[index * 2 + 1])?;
        *output = (high << 4) | low;
    }
    Some(decoded)
}

const fn lower_hex_nibble(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        _ => None,
    }
}

fn is_lower_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn encode_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

fn valid_signed_r2_get_url(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_SIGNED_GENERATION_DOWNLOAD_URL_BYTES
        || value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        || value.contains('#')
    {
        return false;
    }
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    let Some((authority, path_and_query)) = rest.split_once('/') else {
        return false;
    };
    const R2_SUFFIX: &str = ".r2.cloudflarestorage.com";
    let Some(account_id) = authority.strip_suffix(R2_SUFFIX) else {
        return false;
    };
    if account_id.len() != 32
        || !account_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || authority.contains('@')
        || authority.contains(':')
    {
        return false;
    }
    let Some((path, query)) = path_and_query.split_once('?') else {
        return false;
    };
    if path.is_empty() || query.is_empty() {
        return false;
    }
    let required = [
        "X-Amz-Algorithm=AWS4-HMAC-SHA256",
        "X-Amz-Credential=",
        "X-Amz-Date=",
        "X-Amz-Expires=",
        "X-Amz-SignedHeaders=host",
        "X-Amz-Signature=",
    ];
    required.iter().all(|needle| query.contains(needle))
}

fn accepted_response(
    response: MachineHttpResponse,
) -> Result<MachineHttpResponse, ShippingControlPlaneError> {
    if (200..=299).contains(&response.status()) {
        Ok(response)
    } else if matches!(response.status(), 408 | 429) || (500..=599).contains(&response.status()) {
        // A state-changing command might have committed before a timeout,
        // throttle or backend error. Retain the same idempotency cursor for
        // read/replay. ACL refusals (401/403), stale fencing (409) and other
        // definitive 4xx never extend the lease and are not retried.
        Err(ShippingControlPlaneError::HttpServerUncertain)
    } else {
        Err(ShippingControlPlaneError::HttpStatus)
    }
}

fn decode_coordinator_response(
    response: MachineHttpResponse,
) -> Result<CoordinatorResponseDto, ShippingControlPlaneError> {
    let response = accepted_response(response)?;
    serde_json::from_slice(response.body()).map_err(|_| ShippingControlPlaneError::InvalidResponse)
}

#[cfg(any(windows, test))]
fn classify_closed_ownership(
    response: &CoordinatorResponseDto,
    tenant_id: &TenantId,
    profile_id: &ProfileId,
) -> Result<ClosedOwnershipObservation, ShippingControlPlaneError> {
    let projection = &response.projection;
    if response.outcome != CoordinatorOutcomeDto::Snapshot
        || response.version == 0
        || projection.tenant_id != tenant_id.as_str()
        || projection.profile_id != profile_id.as_str()
        || projection.version != response.version
        || projection.sequence != response.sequence
        || response.fencing_token.is_some()
        // The Worker copies the active epoch into its snapshot envelope.
        // This is observation only, never a new fencing credential.
        || response.epoch != projection.active_epoch
    {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    // A read never cancels a live writer or pending claim. Even a historical
    // clean receipt cannot release a newer writer on another device.
    if projection.active_session_id.is_some()
        || projection.active_device_id.is_some()
        || projection.active_epoch.is_some()
        || projection.pending_launch_intent_id.is_some()
        || projection.pending_intent_expires_at_ms.is_some()
    {
        return Ok(ClosedOwnershipObservation::Blocked);
    }
    Ok(match projection.status {
        CoordinatorStatusDto::Idle => ClosedOwnershipObservation::Free,
        CoordinatorStatusDto::Uncertain => ClosedOwnershipObservation::RecoveryRequired,
        _ => ClosedOwnershipObservation::Blocked,
    })
}

fn validate_snapshot(
    response: &CoordinatorResponseDto,
    tenant_id: &TenantId,
    profile_id: &ProfileId,
) -> Result<(), ShippingControlPlaneError> {
    // A GET observes existing state, so the server marks it replayed/non-appending.
    // Only a fresh Claim response below can establish lease ownership.
    if response.outcome != CoordinatorOutcomeDto::Snapshot
        || response.version == 0
        || response.projection.tenant_id != tenant_id.as_str()
        || response.projection.profile_id != profile_id.as_str()
        || response.projection.version != response.version
        || response.projection.sequence != response.sequence
        || response.projection.status != CoordinatorStatusDto::Idle
        || response.projection.active_session_id.is_some()
        || response.projection.active_device_id.is_some()
        || response.projection.active_epoch.is_some()
        || response.fencing_token.is_some()
        || response.epoch.is_some()
    {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_active_projection(
    response: &CoordinatorResponseDto,
    expected_outcome: CoordinatorOutcomeDto,
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    device_id: &DeviceId,
    session_id: &SessionId,
    expected_sequence: u64,
    allow_exact_idempotent_replay: bool,
) -> Result<(u64, ControlPlaneLeaseTiming), ShippingControlPlaneError> {
    if response.outcome != expected_outcome
        || (response.replayed && !allow_exact_idempotent_replay)
        || response.sequence != expected_sequence
        || response.version == 0
        || response.projection.tenant_id != tenant_id.as_str()
        || response.projection.profile_id != profile_id.as_str()
        || response.projection.version != response.version
        || response.projection.sequence != response.sequence
        || response.projection.status != CoordinatorStatusDto::Active
        || response.projection.active_session_id.as_deref() != Some(session_id.as_str())
        || response.projection.active_device_id.as_deref() != Some(device_id.as_str())
    {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    let epoch = response
        .projection
        .active_epoch
        .ok_or(ShippingControlPlaneError::InvalidResponse)?;
    if epoch == 0 {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    let timing = lease_timing(
        response.projection.idle_expires_at_ms,
        response.projection.hard_expires_at_ms,
    )?;
    Ok((epoch, timing))
}

fn lease_timing(
    idle_expires_at_ms: Option<u64>,
    hard_expires_at_ms: Option<u64>,
) -> Result<ControlPlaneLeaseTiming, ShippingControlPlaneError> {
    let idle_expires_at_ms =
        idle_expires_at_ms.ok_or(ShippingControlPlaneError::InvalidResponse)?;
    let hard_expires_at_ms =
        hard_expires_at_ms.ok_or(ShippingControlPlaneError::InvalidResponse)?;
    if idle_expires_at_ms == 0 || hard_expires_at_ms == 0 || idle_expires_at_ms > hard_expires_at_ms
    {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    Ok(ControlPlaneLeaseTiming {
        idle_expires_at_ms,
        hard_expires_at_ms,
    })
}

fn validate_released_response(
    response: &CoordinatorResponseDto,
    cursor: &CoordinatorCursor,
    expected_sequence: u64,
    disposition: CoordinatorReleaseDispositionDto,
    allow_exact_replay: bool,
) -> Result<(), ShippingControlPlaneError> {
    let expected_status = match disposition {
        CoordinatorReleaseDispositionDto::Clean => CoordinatorStatusDto::Idle,
        CoordinatorReleaseDispositionDto::Dirty => CoordinatorStatusDto::Dirty,
        CoordinatorReleaseDispositionDto::Uncertain => CoordinatorStatusDto::Uncertain,
    };
    if response.outcome != CoordinatorOutcomeDto::Released
        || (response.replayed && !allow_exact_replay)
        || response.sequence != expected_sequence
        || response.version == 0
        || response.projection.tenant_id != cursor.tenant_id.as_str()
        || response.projection.profile_id != cursor.profile_id.as_str()
        || response.projection.version != response.version
        || response.projection.sequence != response.sequence
        || response.projection.status != expected_status
        || response.projection.active_session_id.is_some()
        || response.projection.active_device_id.is_some()
        || response.projection.active_epoch.is_some()
        || response.fencing_token.is_some()
        || response.epoch.is_some()
    {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    Ok(())
}

fn cursor_matches_lease(cursor: &CoordinatorCursor, lease: &ProfileLease) -> bool {
    cursor.tenant_id == *lease.tenant_id()
        && cursor.profile_id == *lease.profile_id()
        && cursor.device_id == *lease.device_id()
        && cursor.session_id == *lease.session_id()
        && cursor.epoch == lease.epoch()
        && cursor.fencing_token == *lease.fencing_token()
}

fn coordinator_path(tenant_id: &TenantId, profile_id: &ProfileId) -> String {
    BRIDGE_PROFILE_COORDINATOR_PATH_TEMPLATE
        .replace("{tenantId}", tenant_id.as_str())
        .replace("{profileId}", profile_id.as_str())
}

fn generation_write_admission_path(tenant_id: &TenantId, profile_id: &ProfileId) -> String {
    BRIDGE_GENERATION_WRITE_ADMISSION_PATH_TEMPLATE
        .replace("{tenantId}", tenant_id.as_str())
        .replace("{profileId}", profile_id.as_str())
}

fn generation_reopen_path(tenant_id: &TenantId, profile_id: &ProfileId, template: &str) -> String {
    template
        .replace("{tenantId}", tenant_id.as_str())
        .replace("{profileId}", profile_id.as_str())
}

fn unique_value(prefix: &str) -> Result<String, ShippingControlPlaneError> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ShippingControlPlaneError::Clock)?
        .as_millis();
    let sequence = REQUEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    Ok(format!(
        "{prefix}_{millis}_{}_{}",
        std::process::id(),
        sequence
    ))
}

fn next_correlation_id() -> Result<CorrelationId, ShippingControlPlaneError> {
    CorrelationId::parse(unique_value("corr")?).map_err(|_| ShippingControlPlaneError::Clock)
}

fn next_session_id() -> Result<SessionId, ShippingControlPlaneError> {
    SessionId::parse(unique_value("session")?).map_err(|_| ShippingControlPlaneError::Clock)
}

fn next_idempotency_key() -> Result<IdempotencyKey, ShippingControlPlaneError> {
    IdempotencyKey::parse(unique_value("idem")?).map_err(|_| ShippingControlPlaneError::Clock)
}

pub(crate) fn write_admission_from_response(
    response: MachineHttpResponse,
) -> Result<GenerationWriteAdmission, ShippingControlPlaneError> {
    let response = decode_write_admission_response(response)?;
    if !response.admitted() {
        return Err(ShippingControlPlaneError::InvalidResponse);
    }
    Ok(GenerationWriteAdmission::approved())
}

#[cfg(test)]
mod tests {
    use super::{
        ClosedOwnershipObservation, ControlPlaneCoordinator, ControlPlaneEnrollment,
        ControlPlaneLeaseTiming, CoordinatorCursor, MAX_SEALING_MATERIAL_RESPONSE_BYTES,
        MachineHttpMethod, MachineHttpPort, MachineHttpResponse, SharedControlPlaneCoordinator,
        ShippingControlPlaneError, classify_closed_ownership, lease_timing,
        safe_machine_problem_code, valid_signed_r2_get_url, validate_active_projection,
        validate_snapshot,
    };
    use crate::dirty_generation::GenerationWriteAdmissionPort;
    use crate::generation_reopen::GenerationReopenControlPort;
    use crate::operator_flow::EnrollmentPort;
    use application_ports::{ProfileCoordinatorPort, ProfileCoordinatorRuntimePort};
    use bridge_domain::ClaimUri;
    use control_plane_contract::coordinator_api::{
        CoordinatorCommandDto, CoordinatorCommandRequestDto, CoordinatorOutcomeDto,
        CoordinatorProjectionDto, CoordinatorReleaseDispositionDto, CoordinatorResponseDto,
        CoordinatorStatusDto,
    };
    use control_plane_contract::generation_admission_api::{
        BRIDGE_GENERATION_WRITE_ADMISSION_PATH_TEMPLATE, BridgeGenerationWriteAdmissionRequest,
        BridgeGenerationWriteAdmissionResponse,
    };
    use control_plane_contract::generation_reopen_api::{
        BRIDGE_PROFILE_GENERATION_DOWNLOAD_CAPABILITY_PATH_TEMPLATE,
        BridgeGenerationDownloadCapabilityRequest, BridgeGenerationDownloadCapabilityResponse,
        GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS,
    };
    use encrypted_generation_domain::canonical_generation_object_key;
    use profile_platform_primitives::{
        CorrelationId, DeviceId, FencingToken, GenerationId, ProfileId, SessionId, TenantId,
        UnixMillis,
    };
    use session_domain::ProfileLease;
    use std::collections::VecDeque;

    #[test]
    fn cold_retirement_requires_local_restore_mode_and_exact_native_evidence()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant = TenantId::parse("tenant_cold_retirement")?;
        let profile = ProfileId::parse("profile_cold_retirement")?;
        let generation = GenerationId::parse("generation_cold_retirement")?;
        let mut normal = ControlPlaneCoordinator::new(SealingMachineHttp::default());
        assert_eq!(
            normal.admit_cold_current_retirement(&tenant, &profile, &generation, 2, &[], [0; 32],),
            Err(ShippingControlPlaneError::InvalidResponse),
            "an active coordinator is never an independent cold recovery proof",
        );
        let mut restore =
            ControlPlaneCoordinator::for_local_current_restore(SealingMachineHttp::default());
        assert_eq!(
            restore.admit_cold_current_retirement(&tenant, &profile, &generation, 2, &[], [0; 32],),
            Err(ShippingControlPlaneError::InvalidResponse),
            "missing native cold evidence must not issue any retirement request",
        );
        Ok(())
    }

    #[test]
    fn sealing_http_status_distinguishes_uncertain_server_effect_from_acl_denial() {
        use super::decode_write_admission_response;
        for status in [408, 429, 500, 502, 503] {
            assert!(matches!(
                decode_write_admission_response(MachineHttpResponse::new(
                    status,
                    b"secret-payload-to-zeroize".to_vec()
                )),
                Err(ShippingControlPlaneError::HttpServerUncertain)
            ));
        }
        for status in [400, 401, 403, 404, 409, 422] {
            assert!(matches!(
                decode_write_admission_response(MachineHttpResponse::new(status, Vec::new())),
                Err(ShippingControlPlaneError::HttpStatus)
            ));
        }
    }

    #[test]
    fn shared_sealing_owner_preserves_transport_and_rejection_provenance() {
        use crate::dirty_generation::WriteAdmissionFailure as Cause;
        use ShippingControlPlaneError as Error;
        for (error, expected) in [
            (Error::Transport, Cause::Transport),
            (Error::HttpServerUncertain, Cause::ServerUncertain),
            (Error::HttpStatus, Cause::Rejected),
            (Error::LaunchLeaseConflict, Cause::Rejected),
            (Error::InvalidResponse, Cause::Unavailable),
            (Error::Clock, Cause::Unavailable),
        ] {
            assert_eq!(
                <ControlPlaneCoordinator<SealingMachineHttp> as GenerationWriteAdmissionPort>::
                    classify_error(&error),
                expected
            );
            assert_eq!(
                <SharedControlPlaneCoordinator<SealingMachineHttp> as GenerationWriteAdmissionPort>::
                    classify_error(&error),
                expected,
                "the production shared Coordinator must not erase transport evidence"
            );
        }
    }

    #[test]
    fn download_refusal_evidence_is_bounded_and_contains_only_trusted_problem_fields()
    -> Result<(), Box<dyn std::error::Error>> {
        let request_id = CorrelationId::parse("corr_reopen_refusal_01")?;
        let known = serde_json::to_vec(&control_plane_contract::public_api::ProblemPayload {
            problem_type: "urn:part-crm:problem:lease-conflict".to_owned(),
            title: "Lease Conflict".to_owned(),
            status: 409,
            code: "lease_conflict".to_owned(),
            correlation_id: request_id.as_str().to_owned(),
        })?;
        let response = MachineHttpResponse::new(409, known.clone());
        assert_eq!(
            safe_machine_problem_code(&response, &request_id),
            Some("lease_conflict")
        );
        // The existing generation-reopen owner also emits a precise generation conflict.
        let not_verified =
            serde_json::to_vec(&control_plane_contract::public_api::ProblemPayload {
                problem_type: "urn:part-crm:problem:internal-failure".to_owned(),
                title: "Generation Not Verified".to_owned(),
                status: 409,
                code: "generation_not_verified".to_owned(),
                correlation_id: request_id.as_str().to_owned(),
            })?;
        assert_eq!(
            safe_machine_problem_code(&MachineHttpResponse::new(409, not_verified), &request_id),
            Some("generation_not_verified")
        );
        let wrong_status = MachineHttpResponse::new(403, known);
        assert_eq!(safe_machine_problem_code(&wrong_status, &request_id), None);
        let foreign = CorrelationId::parse("corr_other_reopen_refusal_01")?;
        assert_eq!(safe_machine_problem_code(&response, &foreign), None);
        let secret_body = MachineHttpResponse::new(409, b"SECRET=presigned-url".to_vec());
        assert_eq!(safe_machine_problem_code(&secret_body, &request_id), None);
        let oversized_body = MachineHttpResponse::new(409, vec![b'X'; 2049]);
        assert_eq!(
            safe_machine_problem_code(&oversized_body, &request_id),
            None
        );
        Ok(())
    }

    #[test]
    fn only_correlated_409_lease_conflict_is_launch_busy() -> Result<(), Box<dyn std::error::Error>>
    {
        use crate::operator_flow::EnrollmentFailureKind;
        let corr = CorrelationId::parse("corr_enroll_lease_01")?;
        let other = CorrelationId::parse("corr_enroll_other_01")?;
        let valid = MachineHttpResponse::new(
            409,
            serde_json::to_vec(&control_plane_contract::public_api::ProblemPayload {
                problem_type: "urn:part-crm:problem:lease-conflict".into(),
                title: "Lease Conflict".into(),
                status: 409,
                code: "lease_conflict".into(),
                correlation_id: corr.as_str().into(),
            })?,
        );
        assert!(super::is_verified_launch_lease_conflict(&valid, &corr));
        assert!(!super::is_verified_launch_lease_conflict(&valid, &other));
        assert!(!super::is_verified_launch_lease_conflict(
            &MachineHttpResponse::new(403, valid.body().to_vec()),
            &corr
        ));
        assert!(!super::is_verified_launch_lease_conflict(
            &MachineHttpResponse::new(409, b"lease_conflict".to_vec()),
            &corr
        ));
        type Enrollment = ControlPlaneEnrollment<FakeMachineHttp>;
        assert_eq!(
            <Enrollment as EnrollmentPort>::classify_error(
                &ShippingControlPlaneError::LaunchLeaseConflict
            ),
            EnrollmentFailureKind::LeaseConflict
        );
        assert_eq!(
            <Enrollment as EnrollmentPort>::classify_error(
                &ShippingControlPlaneError::HttpServerUncertain
            ),
            EnrollmentFailureKind::ServiceUncertain
        );
        assert_eq!(
            <Enrollment as EnrollmentPort>::classify_error(&ShippingControlPlaneError::HttpStatus),
            EnrollmentFailureKind::Other
        );
        Ok(())
    }

    /// FIX-06: exercise the shipping HTTP adapter, not just its helper.
    /// The request correlation is generated by the real redemption owner.
    /// Only the matching trusted lease-conflict answer may become Busy.
    #[test]
    fn real_redemption_adapter_preserves_only_verified_lease_conflict()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::operator_flow::EnrollmentFailureKind;

        #[derive(Clone, Copy)]
        enum Refusal {
            VerifiedConflict,
            ForeignCorrelation,
            Forbidden,
            StaleClaim,
            TemporaryServer,
            MalformedConflict,
            Transport,
        }

        struct RefusingMachineHttp(Refusal);

        impl MachineHttpPort for RefusingMachineHttp {
            type Error = ();

            fn request(
                &mut self,
                method: MachineHttpMethod,
                path: &str,
                correlation_id: &CorrelationId,
                body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, Self::Error> {
                assert_eq!(method, MachineHttpMethod::PostJson);
                assert_eq!(
                    path,
                    control_plane_contract::profile_launch_api::BRIDGE_PROFILE_LAUNCH_REDEMPTION_PATH
                );
                assert!(body.is_some_and(|bytes| bytes.windows(5).any(|slice| slice == b"claim")));
                if matches!(self.0, Refusal::Transport) {
                    return Err(());
                }
                let status = match self.0 {
                    Refusal::Forbidden => 403,
                    Refusal::StaleClaim => 404,
                    Refusal::TemporaryServer => 503,
                    _ => 409,
                };
                let body = if matches!(self.0, Refusal::MalformedConflict) {
                    b"lease_conflict".to_vec()
                } else {
                    serde_json::to_vec(&control_plane_contract::public_api::ProblemPayload {
                        problem_type: "urn:part-crm:problem:lease-conflict".into(),
                        title: "Lease Conflict".into(),
                        status,
                        code: "lease_conflict".into(),
                        correlation_id: if matches!(self.0, Refusal::ForeignCorrelation) {
                            "corr_foreign_request_01".into()
                        } else {
                            correlation_id.as_str().into()
                        },
                    })
                    .map_err(|_| ())?
                };
                Ok(MachineHttpResponse::new(status, body))
            }
        }

        let cases = [
            (
                Refusal::VerifiedConflict,
                ShippingControlPlaneError::LaunchLeaseConflict,
                EnrollmentFailureKind::LeaseConflict,
            ),
            (
                Refusal::ForeignCorrelation,
                ShippingControlPlaneError::HttpStatus,
                EnrollmentFailureKind::Other,
            ),
            (
                Refusal::Forbidden,
                ShippingControlPlaneError::HttpStatus,
                EnrollmentFailureKind::Other,
            ),
            (
                Refusal::StaleClaim,
                ShippingControlPlaneError::HttpStatus,
                EnrollmentFailureKind::Other,
            ),
            (
                Refusal::TemporaryServer,
                ShippingControlPlaneError::HttpServerUncertain,
                EnrollmentFailureKind::ServiceUncertain,
            ),
            (
                Refusal::MalformedConflict,
                ShippingControlPlaneError::HttpStatus,
                EnrollmentFailureKind::Other,
            ),
            (
                Refusal::Transport,
                ShippingControlPlaneError::Transport,
                EnrollmentFailureKind::ServiceUncertain,
            ),
        ];
        for (reply, expected, classification) in cases {
            let mut enrollment = ControlPlaneEnrollment::new(RefusingMachineHttp(reply));
            let observed = enrollment.redeem_claim(
                &ClaimUri::parse("profilebridge://claim/claim_01JBRIDGE_FEASIBILITY")?,
                &DeviceId::parse("device_01JBRIDGE")?,
                UnixMillis::new(1),
            );
            assert_eq!(observed, Err(expected));
            assert_eq!(
                <ControlPlaneEnrollment<RefusingMachineHttp> as EnrollmentPort>::classify_error(
                    &expected,
                ),
                classification,
            );
        }
        Ok(())
    }

    #[derive(Default)]
    struct FakeMachineHttp {
        responses: VecDeque<MachineHttpResponse>,
    }

    impl MachineHttpPort for FakeMachineHttp {
        type Error = ();

        fn request(
            &mut self,
            method: MachineHttpMethod,
            _path: &str,
            _correlation_id: &CorrelationId,
            body: Option<&[u8]>,
        ) -> Result<MachineHttpResponse, Self::Error> {
            assert_eq!(method, MachineHttpMethod::PostJson);
            assert!(body.is_some_and(|value| {
                String::from_utf8_lossy(value).contains("claim_01JBRIDGE_FEASIBILITY")
            }));
            self.responses.pop_front().ok_or(())
        }
    }

    #[derive(Default)]
    struct SealingMachineHttp {
        responses: VecDeque<MachineHttpResponse>,
        requests: Vec<(MachineHttpMethod, String, Vec<u8>)>,
    }

    impl MachineHttpPort for SealingMachineHttp {
        type Error = ();

        fn request(
            &mut self,
            method: MachineHttpMethod,
            path: &str,
            _correlation_id: &CorrelationId,
            body: Option<&[u8]>,
        ) -> Result<MachineHttpResponse, Self::Error> {
            self.requests.push((
                method,
                path.to_owned(),
                body.map_or_else(Vec::new, <[u8]>::to_vec),
            ));
            self.responses.pop_front().ok_or(())
        }
    }

    #[test]
    fn ready_successor_commit_excludes_concurrent_heartbeat_and_preserves_uncertainty()
    -> Result<(), Box<dyn std::error::Error>> {
        use ShippingControlPlaneError as Error;
        let lease = ProfileLease::issue(
            TenantId::parse("tenant_commit_heartbeat_01")?,
            ProfileId::parse("profile_commit_heartbeat_01")?,
            SessionId::parse("session_commit_heartbeat_01")?,
            DeviceId::parse("device_commit_heartbeat_01")?,
            7,
            FencingToken::parse("fence_commit_heartbeat_01")?,
        )?;
        let shared = SharedControlPlaneCoordinator::test_with_lease(
            SealingMachineHttp {
                responses: VecDeque::new(),
                requests: Vec::new(),
            },
            &lease,
        );
        assert_eq!(
            shared.with_successor_commit(&lease, || Err(Error::HttpServerUncertain)),
            Err(Error::HttpServerUncertain)
        );
        assert!(
            shared.inner.try_lock().is_ok(),
            "an uncertain Commit releases admission"
        );

        // No sleeps or scheduling assumption: the competing heartbeat
        // independently observes the same mutex held inside Commit.
        let (begin_tx, begin_rx) = std::sync::mpsc::channel();
        let (contended_tx, contended_rx) = std::sync::mpsc::channel();
        std::thread::scope(|threads| {
            let mut heartbeat = shared.clone();
            let heartbeat_lease = lease.clone();
            let task = threads.spawn(move || {
                begin_rx.recv().map_err(|_| Error::InvalidResponse)?;
                let contended = matches!(
                    heartbeat.inner.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                );
                contended_tx
                    .send(contended)
                    .map_err(|_| Error::InvalidResponse)?;
                heartbeat.heartbeat_lease(&heartbeat_lease)
            });
            assert_eq!(
                shared.with_successor_commit(&lease, move || {
                    begin_tx.send(()).map_err(|_| Error::InvalidResponse)?;
                    assert!(contended_rx.recv().map_err(|_| Error::InvalidResponse)?);
                    Ok(())
                }),
                Ok(())
            );
            assert!(matches!(task.join(), Ok(Err(Error::Transport))));
        });
        {
            let locked = shared
                .inner
                .lock()
                .map_err(|_| "coordinator lock poisoned")?;
            assert_eq!(locked.transport.requests.len(), 1);
            let cursor = locked.cursor.as_ref().ok_or(Error::InvalidResponse)?;
            assert!(cursor.pending_heartbeat.is_some());
        }
        let mut rejected_commit_calls = 0;
        assert_eq!(
            shared.with_successor_commit(&lease, || {
                rejected_commit_calls += 1;
                Ok(())
            }),
            Err(Error::HttpServerUncertain)
        );
        assert_eq!(rejected_commit_calls, 0);
        {
            let mut locked = shared
                .inner
                .lock()
                .map_err(|_| "coordinator lock poisoned")?;
            let cursor = locked.cursor.as_mut().ok_or(Error::InvalidResponse)?;
            cursor.pending_heartbeat = None;
            cursor.timing.idle_expires_at_ms = 0;
        }
        assert_eq!(
            shared.with_successor_commit(&lease, || {
                rejected_commit_calls += 1;
                Ok(())
            }),
            Err(Error::HttpServerUncertain)
        );
        assert_eq!(rejected_commit_calls, 0);
        Ok(())
    }

    #[test]
    fn concurrent_scoped_renewals_serialize_on_one_cursor() -> Result<(), Box<dyn std::error::Error>>
    {
        let tenant = TenantId::parse("tenant_shared_heartbeat_01")?;
        let profile = ProfileId::parse("profile_shared_heartbeat_01")?;
        let device = DeviceId::parse("device_shared_heartbeat_01")?;
        let session = SessionId::parse("session_shared_heartbeat_01")?;
        let fence = FencingToken::parse("fence_shared_heartbeat_01")?;
        let lease = ProfileLease::issue(
            tenant.clone(),
            profile.clone(),
            session.clone(),
            device.clone(),
            7,
            fence.clone(),
        )?;
        let accepted = |sequence: u64| -> Result<_, serde_json::Error> {
            let response = CoordinatorResponseDto {
                outcome: CoordinatorOutcomeDto::HeartbeatAccepted,
                version: sequence + 1,
                sequence,
                replayed: false,
                fencing_token: Some(fence.as_str().to_owned()),
                epoch: Some(7),
                projection: CoordinatorProjectionDto {
                    tenant_id: tenant.as_str().to_owned(),
                    profile_id: profile.as_str().to_owned(),
                    status: CoordinatorStatusDto::Active,
                    version: sequence + 1,
                    sequence,
                    next_epoch: 8,
                    active_session_id: Some(session.as_str().to_owned()),
                    active_device_id: Some(device.as_str().to_owned()),
                    active_epoch: Some(7),
                    idle_expires_at_ms: Some(60_000 + sequence),
                    hard_expires_at_ms: Some(900_000 + sequence),
                    drain_deadline_ms: None,
                    pending_launch_intent_id: None,
                    pending_intent_expires_at_ms: None,
                    native_activity: None,
                },
            };
            Ok(MachineHttpResponse::new(
                200,
                serde_json::to_vec(&response)?,
            ))
        };
        let shared = SharedControlPlaneCoordinator::new(ControlPlaneCoordinator {
            local_current_restore: false,
            transport: SealingMachineHttp {
                responses: VecDeque::from([accepted(14)?, accepted(15)?]),
                requests: Vec::new(),
            },
            cursor: Some(CoordinatorCursor {
                tenant_id: tenant,
                profile_id: profile,
                device_id: device,
                session_id: session,
                epoch: 7,
                fencing_token: fence,
                version: 14,
                sequence: 13,
                timing: ControlPlaneLeaseTiming {
                    idle_expires_at_ms: 30_000,
                    hard_expires_at_ms: 900_000,
                },
                pending_heartbeat: None,
                pending_release: None,
            }),
        });
        let mut first = shared.clone();
        let mut second = shared.clone();
        std::thread::scope(|scope| {
            let a = scope.spawn(|| first.heartbeat_lease(&lease));
            let b = scope.spawn(|| second.heartbeat_lease(&lease));
            assert!(matches!(a.join(), Ok(Ok(()))));
            assert!(matches!(b.join(), Ok(Ok(()))));
        });
        let locked = shared
            .inner
            .lock()
            .map_err(|_| "coordinator lock poisoned")?;
        assert_eq!(locked.transport.requests.len(), 2);
        let requests: Vec<CoordinatorCommandRequestDto> = locked
            .transport
            .requests
            .iter()
            .map(|(_, _, body)| serde_json::from_slice(body))
            .collect::<Result<_, _>>()?;
        assert_eq!(requests[0].sequence, 14);
        assert_eq!(requests[1].sequence, 15);
        assert_ne!(requests[0].idempotency_key, requests[1].idempotency_key);
        assert!(matches!(
            requests[0].command,
            CoordinatorCommandDto::RenewLease { .. }
        ));
        assert!(matches!(
            requests[1].command,
            CoordinatorCommandDto::RenewLease { .. }
        ));
        drop(locked);
        assert_eq!(shared.runtime_timing()?.hard_expires_at_ms(), 900_015);
        Ok(())
    }

    #[derive(Default)]
    struct LostHeartbeatResponseTransport {
        requests: Vec<Vec<u8>>,
        first_response: Option<MachineHttpResponse>,
        replay: Option<MachineHttpResponse>,
        snapshot: Option<MachineHttpResponse>,
        snapshot_reads: u64,
    }

    impl MachineHttpPort for LostHeartbeatResponseTransport {
        type Error = ();

        fn request(
            &mut self,
            method: MachineHttpMethod,
            _path: &str,
            _correlation_id: &CorrelationId,
            body: Option<&[u8]>,
        ) -> Result<MachineHttpResponse, Self::Error> {
            if method == MachineHttpMethod::Get {
                assert!(body.is_none());
                self.snapshot_reads += 1;
                return self.snapshot.take().ok_or(());
            }
            assert_eq!(method, MachineHttpMethod::PostJson);
            self.requests.push(body.ok_or(())?.to_vec());
            if self.requests.len() == 1 {
                // Either transport dropped the first reply, or an upstream
                // timeout/throttle/5xx was received after a possible commit.
                self.first_response.take().ok_or(())
            } else {
                self.replay.take().ok_or(())
            }
        }
    }

    #[test]
    fn lost_heartbeat_reply_reuses_exact_idempotency_and_accepts_only_own_replay()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant_id = TenantId::parse("tenant_heartbeat_exact_01")?;
        let profile_id = ProfileId::parse("profile_heartbeat_exact_01")?;
        let device_id = DeviceId::parse("device_heartbeat_exact_01")?;
        let session_id = SessionId::parse("session_heartbeat_exact_01")?;
        let fencing = FencingToken::parse("fence_heartbeat_exact_01")?;
        let lease = ProfileLease::issue(
            tenant_id.clone(),
            profile_id.clone(),
            session_id.clone(),
            device_id.clone(),
            7,
            fencing.clone(),
        )?;
        let original = CoordinatorResponseDto {
            outcome: CoordinatorOutcomeDto::HeartbeatAccepted,
            version: 12,
            sequence: 14,
            replayed: true,
            fencing_token: Some(fencing.as_str().to_owned()),
            epoch: Some(7),
            projection: CoordinatorProjectionDto {
                tenant_id: tenant_id.as_str().to_owned(),
                profile_id: profile_id.as_str().to_owned(),
                status: CoordinatorStatusDto::Active,
                version: 12,
                sequence: 14,
                next_epoch: 8,
                active_session_id: Some(session_id.as_str().to_owned()),
                active_device_id: Some(device_id.as_str().to_owned()),
                active_epoch: Some(7),
                idle_expires_at_ms: Some(60_000),
                hard_expires_at_ms: Some(900_000),
                drain_deadline_ms: None,
                pending_launch_intent_id: None,
                pending_intent_expires_at_ms: None,
                native_activity: Some(super::CoordinatorNativeActivityDto::BrowserOpen),
            },
        };
        let replay = MachineHttpResponse::new(200, serde_json::to_vec(&original)?);
        let mut fresh = original.clone();
        fresh.outcome = CoordinatorOutcomeDto::Snapshot;
        fresh.fencing_token = None;
        fresh.epoch = fresh.projection.active_epoch;
        let snapshot = MachineHttpResponse::new(200, serde_json::to_vec(&fresh)?);
        // All these first-call outcomes share the same idempotent recovery
        // path. No initial result extends the confirmed lease.
        for initial_status in [None, Some(408), Some(429), Some(503)] {
            let mut coordinator = ControlPlaneCoordinator {
                local_current_restore: false,
                transport: LostHeartbeatResponseTransport {
                    requests: Vec::new(),
                    first_response: initial_status
                        .map(|status| MachineHttpResponse::new(status, Vec::new())),
                    replay: Some(replay.clone()),
                    snapshot: Some(snapshot.clone()),
                    snapshot_reads: 0,
                },
                cursor: Some(CoordinatorCursor {
                    tenant_id: tenant_id.clone(),
                    profile_id: profile_id.clone(),
                    device_id: device_id.clone(),
                    session_id: session_id.clone(),
                    epoch: 7,
                    fencing_token: fencing.clone(),
                    version: 11,
                    sequence: 13,
                    timing: ControlPlaneLeaseTiming {
                        idle_expires_at_ms: 30_000,
                        hard_expires_at_ms: 900_000,
                    },
                    pending_heartbeat: None,
                    pending_release: None,
                }),
            };
            let first_error = if initial_status.is_some() {
                ShippingControlPlaneError::HttpServerUncertain
            } else {
                ShippingControlPlaneError::Transport
            };
            assert_eq!(
                coordinator.renew_native_lease(
                    &lease,
                    Some(super::CoordinatorNativeActivityDto::BrowserOpen),
                ),
                Err(first_error)
            );
            assert!(coordinator.heartbeat_transport_uncertain(&first_error));
            assert!(
                coordinator
                    .cursor
                    .as_ref()
                    .ok_or("missing cursor")?
                    .pending_heartbeat
                    .is_some()
            );
            assert_eq!(coordinator.runtime_timing()?.idle_expires_at_ms(), 30_000);
            // The newer phase cannot replace an unacknowledged request.
            coordinator
                .renew_native_lease(&lease, Some(super::CoordinatorNativeActivityDto::Saving))?;
            assert_eq!(coordinator.transport.requests.len(), 2);
            assert_eq!(coordinator.transport.snapshot_reads, 1);
            assert_eq!(
                coordinator.transport.requests[0],
                coordinator.transport.requests[1]
            );
            let actual: CoordinatorCommandRequestDto =
                serde_json::from_slice(&coordinator.transport.requests[0])?;
            assert_eq!(actual.expected_version, 11);
            assert_eq!(actual.sequence, 14);
            assert!(matches!(
                actual.command,
                CoordinatorCommandDto::RenewLease {
                    native_activity: Some(super::CoordinatorNativeActivityDto::BrowserOpen),
                    ..
                }
            ));
            assert!(
                coordinator
                    .cursor
                    .as_ref()
                    .ok_or("missing cursor")?
                    .pending_heartbeat
                    .is_none()
            );
            assert_eq!(coordinator.runtime_timing()?.idle_expires_at_ms(), 60_000);

            // A historical successful heartbeat may replay AFTER a foreign
            // writer takes over; the fresh coordinator read must reject it.
            let mut foreign = fresh.clone();
            foreign.projection.active_session_id = Some("session_foreign_heartbeat".to_owned());
            coordinator.transport.snapshot =
                Some(MachineHttpResponse::new(200, serde_json::to_vec(&foreign)?));
            let cursor = coordinator.cursor.as_ref().ok_or("missing cursor")?.clone();
            assert_eq!(
                coordinator.prove_replayed_heartbeat_is_still_current(&cursor, &original),
                Err(ShippingControlPlaneError::InvalidResponse)
            );
            assert_eq!(coordinator.transport.snapshot_reads, 2);
            for epoch in [None, Some(8)] {
                let mut invalid = fresh.clone();
                invalid.epoch = epoch;
                coordinator.transport.snapshot =
                    Some(MachineHttpResponse::new(200, serde_json::to_vec(&invalid)?));
                assert_eq!(
                    coordinator.prove_replayed_heartbeat_is_still_current(&cursor, &original),
                    Err(ShippingControlPlaneError::InvalidResponse)
                );
            }
        }
        Ok(())
    }

    #[test]
    fn coordinator_timeout_throttle_and_5xx_retain_exact_heartbeat_cursor_but_refusals_do_not()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant = TenantId::parse("tenant_heartbeat_status_01")?;
        let profile = ProfileId::parse("profile_heartbeat_status_01")?;
        let device = DeviceId::parse("device_heartbeat_status_01")?;
        let session = SessionId::parse("session_heartbeat_status_01")?;
        let fencing = FencingToken::parse("fence_heartbeat_status_01")?;
        let lease = ProfileLease::issue(
            tenant.clone(),
            profile.clone(),
            session.clone(),
            device.clone(),
            9,
            fencing.clone(),
        )?;
        for status in [
            408, 429, 500, 502, 503, 504, 400, 401, 403, 404, 409, 410, 422,
        ] {
            let mut coordinator = ControlPlaneCoordinator {
                local_current_restore: false,
                transport: SealingMachineHttp {
                    responses: VecDeque::from([MachineHttpResponse::new(
                        status,
                        b"untrusted server response".to_vec(),
                    )]),
                    requests: Vec::new(),
                },
                cursor: Some(CoordinatorCursor {
                    tenant_id: tenant.clone(),
                    profile_id: profile.clone(),
                    device_id: device.clone(),
                    session_id: session.clone(),
                    epoch: 9,
                    fencing_token: fencing.clone(),
                    version: 22,
                    sequence: 10,
                    timing: ControlPlaneLeaseTiming {
                        idle_expires_at_ms: 30_000,
                        hard_expires_at_ms: 900_000,
                    },
                    pending_heartbeat: None,
                    pending_release: None,
                }),
            };
            let uncertain = matches!(status, 408 | 429) || status >= 500;
            let expected = if uncertain {
                ShippingControlPlaneError::HttpServerUncertain
            } else {
                ShippingControlPlaneError::HttpStatus
            };
            assert_eq!(coordinator.heartbeat_lease(&lease), Err(expected));
            assert_eq!(
                coordinator.heartbeat_transport_uncertain(&expected),
                uncertain
            );
            assert_eq!(coordinator.transport.requests.len(), 1);
            assert_eq!(coordinator.runtime_timing()?.idle_expires_at_ms(), 30_000);
            assert_eq!(
                coordinator
                    .cursor
                    .as_ref()
                    .ok_or("missing cursor")?
                    .pending_heartbeat
                    .is_some(),
                uncertain
            );
            if uncertain {
                let command: CoordinatorCommandRequestDto =
                    serde_json::from_slice(&coordinator.transport.requests[0].2)?;
                assert_eq!(command.sequence, 11);
                assert_eq!(command.expected_version, 22);
                // There is no authority refresh or second idempotency key here.
                assert!(matches!(
                    command.command,
                    CoordinatorCommandDto::RenewLease { .. }
                ));
            }
        }
        Ok(())
    }

    struct SealingFixture {
        coordinator: ControlPlaneCoordinator<SealingMachineHttp>,
        tenant_id: TenantId,
        profile_id: ProfileId,
        base_generation_id: GenerationId,
        candidate_generation_id: GenerationId,
    }

    impl SealingFixture {
        fn new(response: MachineHttpResponse) -> Result<Self, Box<dyn std::error::Error>> {
            let tenant_id = TenantId::parse("tenant_sealing_adapter_01")?;
            let profile_id = ProfileId::parse("profile_sealing_adapter_01")?;
            let base_generation_id = GenerationId::parse("generation_sealing_base_01")?;
            let candidate_generation_id = GenerationId::parse("generation_sealing_next_01")?;
            let cursor = CoordinatorCursor {
                tenant_id: tenant_id.clone(),
                profile_id: profile_id.clone(),
                device_id: DeviceId::parse("device_sealing_adapter_01")?,
                session_id: SessionId::parse("session_sealing_adapter_01")?,
                epoch: 7,
                fencing_token: FencingToken::parse("fence_sealing_adapter_01")?,
                version: 11,
                sequence: 13,
                timing: ControlPlaneLeaseTiming {
                    idle_expires_at_ms: 30_000,
                    hard_expires_at_ms: 900_000,
                },
                pending_heartbeat: None,
                pending_release: None,
            };
            Ok(Self {
                coordinator: ControlPlaneCoordinator {
                    local_current_restore: false,
                    transport: SealingMachineHttp {
                        responses: VecDeque::from([response]),
                        requests: Vec::new(),
                    },
                    cursor: Some(cursor),
                },
                tenant_id,
                profile_id,
                base_generation_id,
                candidate_generation_id,
            })
        }

        fn request_material(&mut self) -> Result<(), ShippingControlPlaneError> {
            self.coordinator
                .admit_write(
                    &self.tenant_id,
                    &self.profile_id,
                    &self.base_generation_id,
                    &self.candidate_generation_id,
                    [0xab; 32],
                )
                .map(|_| ())
        }
    }

    #[test]
    fn reopen_control_port_preserves_authenticated_owner_error_categories() {
        use crate::generation_reopen::GenerationReopenControlError as Reopen;
        assert_eq!(
            Reopen::from(ShippingControlPlaneError::Transport),
            Reopen::Transport
        );
        assert_eq!(
            Reopen::from(ShippingControlPlaneError::HttpStatus),
            Reopen::HttpStatus
        );
        assert_eq!(
            Reopen::from(ShippingControlPlaneError::HttpServerUncertain),
            Reopen::ServiceTemporarilyUnavailable
        );
        assert_eq!(
            Reopen::from(ShippingControlPlaneError::InvalidResponse),
            Reopen::InvalidResponse
        );
        assert_eq!(
            Reopen::from(ShippingControlPlaneError::Clock),
            Reopen::Clock
        );
    }

    #[test]
    fn read_snapshot_replay_flag_never_substitutes_for_fresh_claim()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant_id = TenantId::parse("tenant_snapshot_01")?;
        let profile_id = ProfileId::parse("profile_snapshot_01")?;
        let device_id = DeviceId::parse("device_snapshot_01")?;
        let session_id = SessionId::parse("session_snapshot_01")?;
        let snapshot = CoordinatorResponseDto {
            outcome: CoordinatorOutcomeDto::Snapshot,
            version: 12,
            sequence: 11,
            replayed: true,
            fencing_token: None,
            epoch: None,
            projection: CoordinatorProjectionDto {
                tenant_id: tenant_id.as_str().to_owned(),
                profile_id: profile_id.as_str().to_owned(),
                status: CoordinatorStatusDto::Idle,
                version: 12,
                sequence: 11,
                next_epoch: 0,
                active_session_id: None,
                active_device_id: None,
                active_epoch: None,
                idle_expires_at_ms: None,
                hard_expires_at_ms: None,
                drain_deadline_ms: None,
                pending_launch_intent_id: Some("launch_snapshot_01".to_owned()),
                pending_intent_expires_at_ms: Some(30_000),
                native_activity: None,
            },
        };
        for replayed in [false, true] {
            let mut observed = snapshot.clone();
            observed.replayed = replayed;
            validate_snapshot(&observed, &tenant_id, &profile_id)?;
        }

        let unsafe_snapshots: &[fn(&mut CoordinatorResponseDto)] = &[
            |value| value.outcome = CoordinatorOutcomeDto::LeaseClaimed,
            |value| value.projection.tenant_id = "tenant_other".to_owned(),
            |value| value.projection.profile_id = "profile_other".to_owned(),
            |value| value.version = 0,
            |value| value.projection.version += 1,
            |value| value.projection.sequence += 1,
            |value| value.projection.status = CoordinatorStatusDto::Active,
            |value| value.projection.status = CoordinatorStatusDto::Draining,
            |value| value.projection.status = CoordinatorStatusDto::Dirty,
            |value| value.projection.status = CoordinatorStatusDto::Uncertain,
            |value| value.projection.active_session_id = Some("session_other".to_owned()),
            |value| value.projection.active_device_id = Some("device_other".to_owned()),
            |value| value.projection.active_epoch = Some(1),
            |value| value.epoch = Some(1),
            |value| value.fencing_token = Some("fence_other".to_owned()),
        ];
        for mutate in unsafe_snapshots {
            let mut observed = snapshot.clone();
            mutate(&mut observed);
            assert_eq!(
                validate_snapshot(&observed, &tenant_id, &profile_id),
                Err(ShippingControlPlaneError::InvalidResponse)
            );
        }

        assert_eq!(
            classify_closed_ownership(&snapshot, &tenant_id, &profile_id)?,
            ClosedOwnershipObservation::Blocked
        );
        let mut closed = snapshot.clone();
        closed.projection.pending_launch_intent_id = None;
        closed.projection.pending_intent_expires_at_ms = None;
        assert_eq!(
            classify_closed_ownership(&closed, &tenant_id, &profile_id)?,
            ClosedOwnershipObservation::Free
        );
        closed.projection.status = CoordinatorStatusDto::Uncertain;
        assert_eq!(
            classify_closed_ownership(&closed, &tenant_id, &profile_id)?,
            ClosedOwnershipObservation::RecoveryRequired
        );
        closed.projection.active_device_id = Some(device_id.as_str().to_owned());
        assert_eq!(
            classify_closed_ownership(&closed, &tenant_id, &profile_id)?,
            ClosedOwnershipObservation::Blocked
        );
        closed.projection.profile_id = "profile_foreign".to_owned();
        assert_eq!(
            classify_closed_ownership(&closed, &tenant_id, &profile_id),
            Err(ShippingControlPlaneError::InvalidResponse)
        );

        let mut claimed = snapshot;
        claimed.outcome = CoordinatorOutcomeDto::LeaseClaimed;
        claimed.version += 1;
        claimed.sequence += 1;
        claimed.projection.version = claimed.version;
        claimed.projection.sequence = claimed.sequence;
        claimed.projection.status = CoordinatorStatusDto::Active;
        claimed.projection.active_session_id = Some(session_id.as_str().to_owned());
        claimed.projection.active_device_id = Some(device_id.as_str().to_owned());
        claimed.projection.active_epoch = Some(1);
        claimed.projection.next_epoch = 2;
        claimed.projection.idle_expires_at_ms = Some(30_000);
        claimed.projection.hard_expires_at_ms = Some(900_000);
        claimed.projection.pending_launch_intent_id = None;
        claimed.projection.pending_intent_expires_at_ms = None;
        claimed.fencing_token = Some("fence_snapshot_01".to_owned());
        claimed.epoch = Some(1);
        for replayed in [false, true] {
            claimed.replayed = replayed;
            let result = validate_active_projection(
                &claimed,
                CoordinatorOutcomeDto::LeaseClaimed,
                &tenant_id,
                &profile_id,
                &device_id,
                &session_id,
                12,
                false,
            );
            if replayed {
                assert_eq!(result, Err(ShippingControlPlaneError::InvalidResponse));
            } else {
                assert_eq!(result?.0, 1);
            }
        }
        Ok(())
    }

    #[test]
    fn active_lease_timing_is_server_owned_and_fail_closed()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            lease_timing(Some(30_000), Some(900_000))?,
            ControlPlaneLeaseTiming {
                idle_expires_at_ms: 30_000,
                hard_expires_at_ms: 900_000,
            }
        );
        assert_eq!(
            lease_timing(None, Some(900_000)),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        assert_eq!(
            lease_timing(Some(30_000), None),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        assert_eq!(
            lease_timing(Some(0), Some(900_000)),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        assert_eq!(
            lease_timing(Some(900_001), Some(900_000)),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        Ok(())
    }

    #[test]
    fn retained_closed_lease_reconnect_resolves_only_the_exact_old_owner()
    -> Result<(), Box<dyn std::error::Error>> {
        use ShippingControlPlaneError as Error;
        use profile_platform_primitives::{ActorContext, ActorId, TenantScope};

        // The adapter and its in-memory cursor are real; only the transport
        // is synthetic. No network, installed profile or cloud write is used.
        type RetainedLeaseFixture = (
            ControlPlaneCoordinator<SealingMachineHttp>,
            ProfileLease,
            ActorContext,
            CoordinatorResponseDto,
        );

        fn fixture() -> Result<RetainedLeaseFixture, Box<dyn std::error::Error>> {
            let mut coordinator =
                SealingFixture::new(MachineHttpResponse::new(503, Vec::new()))?.coordinator;
            coordinator.transport.responses.clear();
            let cursor = coordinator.cursor.as_ref().ok_or("missing cursor")?;
            let lease = ProfileLease::issue(
                cursor.tenant_id.clone(),
                cursor.profile_id.clone(),
                cursor.session_id.clone(),
                cursor.device_id.clone(),
                cursor.epoch,
                cursor.fencing_token.clone(),
            )?;
            let actor = ActorContext::new(
                TenantScope::new(cursor.tenant_id.clone()),
                ActorId::parse("actor_retained_reconnect")?,
                CorrelationId::parse("corr_retained_reconnect")?,
            );
            let active = CoordinatorResponseDto {
                outcome: CoordinatorOutcomeDto::Snapshot,
                version: cursor.version,
                sequence: cursor.sequence,
                replayed: true,
                fencing_token: None,
                epoch: Some(cursor.epoch),
                projection: CoordinatorProjectionDto {
                    tenant_id: cursor.tenant_id.as_str().to_owned(),
                    profile_id: cursor.profile_id.as_str().to_owned(),
                    status: CoordinatorStatusDto::Active,
                    version: cursor.version,
                    sequence: cursor.sequence,
                    next_epoch: cursor.epoch + 1,
                    active_session_id: Some(cursor.session_id.as_str().to_owned()),
                    active_device_id: Some(cursor.device_id.as_str().to_owned()),
                    active_epoch: Some(cursor.epoch),
                    idle_expires_at_ms: Some(30_000),
                    hard_expires_at_ms: Some(900_000),
                    drain_deadline_ms: None,
                    pending_launch_intent_id: None,
                    pending_intent_expires_at_ms: None,
                    native_activity: None,
                },
            };
            Ok((coordinator, lease, actor, active))
        }

        fn no_owner(
            active: &CoordinatorResponseDto,
            status: CoordinatorStatusDto,
            steps: u64,
        ) -> CoordinatorResponseDto {
            let mut result = active.clone();
            result.version += steps;
            result.sequence += steps;
            result.projection.version = result.version;
            result.projection.sequence = result.sequence;
            result.projection.status = status;
            result.projection.active_session_id = None;
            result.projection.active_device_id = None;
            result.projection.active_epoch = None;
            result.epoch = None;
            result.projection.idle_expires_at_ms = None;
            result.projection.hard_expires_at_ms = None;
            result.projection.native_activity = None;
            result
        }
        let reply = |value: &CoordinatorResponseDto| -> Result<_, serde_json::Error> {
            Ok(MachineHttpResponse::new(200, serde_json::to_vec(value)?))
        };

        // Offline Release never gets a reply, but the live cursor keeps the
        // original exact key/version/sequence/fence and Clean/Uncertain intent.
        for clean in [false, true] {
            let (mut owner, lease, actor, active) = fixture()?;
            let offline = if clean {
                owner.close_confirmed_save(&lease)
            } else {
                owner.close_lease(&lease)
            };
            assert_eq!(offline, Err(Error::Transport));
            assert_eq!(owner.transport.requests.len(), 2);
            assert_eq!(owner.transport.requests[0], owner.transport.requests[1]);
            assert!(
                owner
                    .cursor
                    .as_ref()
                    .ok_or("missing cursor")?
                    .pending_release
                    .is_some()
            );
            let mut released = no_owner(
                &active,
                if clean {
                    CoordinatorStatusDto::Idle
                } else {
                    CoordinatorStatusDto::Uncertain
                },
                1,
            );
            released.outcome = CoordinatorOutcomeDto::Released;
            released.replayed = false;
            owner
                .transport
                .responses
                .extend([reply(&active)?, reply(&released)?]);
            owner.reconcile_closed_lease(&actor, &lease)?;
            assert!(owner.cursor.is_none());
            assert_eq!(owner.transport.requests.len(), 4);
            assert_eq!(owner.transport.requests[2].0, MachineHttpMethod::Get);
            assert_eq!(owner.transport.requests[0], owner.transport.requests[3]);
            let command: CoordinatorCommandRequestDto =
                serde_json::from_slice(&owner.transport.requests[3].2)?;
            assert!(
                matches!(command.command, CoordinatorCommandDto::Release { disposition, .. }
                if disposition == if clean { CoordinatorReleaseDispositionDto::Clean } else { CoordinatorReleaseDispositionDto::Uncertain })
            );
        }

        // Real observed fault: the previous heartbeat failed offline; after
        // connection recovery the original session is still active. Resolve
        // exactly that pending Renew and then one fenced uncertain Release.
        let (mut owner, lease, actor, active) = fixture()?;
        assert_eq!(owner.heartbeat_lease(&lease), Err(Error::Transport));
        let mut renewed = active.clone();
        renewed.outcome = CoordinatorOutcomeDto::HeartbeatAccepted;
        renewed.replayed = false;
        renewed.version += 1;
        renewed.sequence += 1;
        renewed.projection.version = renewed.version;
        renewed.projection.sequence = renewed.sequence;
        renewed.projection.idle_expires_at_ms = Some(60_000);
        // Worker emits lease authority only for Claim, not Renew.
        renewed.fencing_token = None;
        renewed.epoch = None;
        let mut released = no_owner(&active, CoordinatorStatusDto::Uncertain, 2);
        released.outcome = CoordinatorOutcomeDto::Released;
        released.replayed = false;
        owner
            .transport
            .responses
            .extend([reply(&active)?, reply(&renewed)?, reply(&released)?]);
        owner.reconcile_closed_lease(&actor, &lease)?;
        assert!(owner.cursor.is_none());
        assert_eq!(owner.transport.requests.len(), 4);
        assert_eq!(owner.transport.requests[0], owner.transport.requests[2]);
        let release: CoordinatorCommandRequestDto =
            serde_json::from_slice(&owner.transport.requests[3].2)?;
        assert_eq!(release.sequence, renewed.sequence + 1);
        assert_eq!(release.expected_version, renewed.version);
        assert!(
            matches!(release.command, CoordinatorCommandDto::Release { session_id, epoch, fencing_token, disposition: CoordinatorReleaseDispositionDto::Uncertain }
            if session_id == lease.session_id().as_str() && epoch == lease.epoch() && fencing_token == lease.fencing_token().as_str())
        );

        // The Renew may have been applied before the reply was lost.
        // Its idempotent replay still needs an authoritative ACTIVE readback.
        let (mut owner, lease, actor, active) = fixture()?;
        assert_eq!(owner.heartbeat_lease(&lease), Err(Error::Transport));
        let mut current = active;
        current.version = renewed.version;
        current.sequence = renewed.sequence;
        current.projection = renewed.projection.clone();
        current.outcome = CoordinatorOutcomeDto::Snapshot;
        current.replayed = true;
        current.epoch = current.projection.active_epoch;
        renewed.replayed = true;
        owner.transport.responses.extend([
            reply(&current)?,
            reply(&renewed)?,
            reply(&current)?,
            reply(&released)?,
        ]);
        owner.reconcile_closed_lease(&actor, &lease)?;
        assert!(owner.cursor.is_none());
        assert_eq!(owner.transport.requests.len(), 5);
        assert_eq!(owner.transport.requests[0], owner.transport.requests[2]);
        assert_eq!(owner.transport.requests[3].0, MachineHttpMethod::Get);
        assert_eq!(owner.transport.requests[4].0, MachineHttpMethod::PostJson);

        // Lost ACK already applied or lease expired before reconnect. A fresh
        // no-owner snapshot resolves the old cursor without a second write.
        for status in [CoordinatorStatusDto::Idle, CoordinatorStatusDto::Uncertain] {
            let (mut owner, lease, actor, active) = fixture()?;
            assert_eq!(owner.close_lease(&lease), Err(Error::Transport));
            owner
                .transport
                .responses
                .push_back(reply(&no_owner(&active, status, 1))?);
            owner.reconcile_closed_lease(&actor, &lease)?;
            assert!(owner.cursor.is_none());
            assert_eq!(owner.transport.requests.len(), 3);
            assert_eq!(owner.transport.requests[2].0, MachineHttpMethod::Get);
        }

        // Foreign owner (even same device/new session), stale epoch, or
        // pending launch is never released by the old local owner.
        for case in 0..10 {
            let (mut owner, lease, actor, mut active) = fixture()?;
            match case {
                0 => active.projection.active_session_id = Some("session_foreign".to_owned()),
                1 => active.projection.active_device_id = Some("device_foreign".to_owned()),
                2 => {
                    active.projection.active_epoch = Some(lease.epoch() + 1);
                    active.epoch = active.projection.active_epoch;
                }
                3 => {
                    active = no_owner(&active, CoordinatorStatusDto::Idle, 1);
                    active.projection.pending_launch_intent_id = Some("launch_pending".to_owned());
                    active.projection.pending_intent_expires_at_ms = Some(80_000);
                }
                4 => {
                    active.version -= 1;
                    active.projection.version = active.version;
                }
                5 => active = no_owner(&active, CoordinatorStatusDto::Idle, 0),
                6 => active.epoch = None,
                7 => active.epoch = Some(lease.epoch() + 1),
                8 => active.fencing_token = Some("fence_unexpected".to_owned()),
                _ => {
                    active = no_owner(&active, CoordinatorStatusDto::Idle, 1);
                    active.epoch = Some(lease.epoch());
                }
            }
            owner.transport.responses.push_back(reply(&active)?);
            assert_eq!(
                owner.reconcile_closed_lease(&actor, &lease),
                Err(if case >= 4 {
                    Error::InvalidResponse
                } else {
                    Error::LaunchLeaseConflict
                })
            );
            assert!(owner.cursor.is_some());
            assert_eq!(owner.transport.requests.len(), 1);
            assert_eq!(owner.transport.requests[0].0, MachineHttpMethod::Get);
        }

        // A terminal refusal is not retried. One read-only reconciliation
        // may prove expiry, otherwise the original refusal remains terminal.
        for expired in [false, true] {
            let (mut owner, lease, actor, active) = fixture()?;
            let fresh = if expired {
                no_owner(&active, CoordinatorStatusDto::Uncertain, 1)
            } else {
                active.clone()
            };
            owner.transport.responses.extend([
                reply(&active)?,
                MachineHttpResponse::new(409, Vec::new()),
                reply(&fresh)?,
            ]);
            let result = owner.reconcile_closed_lease(&actor, &lease);
            assert_eq!(
                result,
                if expired {
                    Ok(())
                } else {
                    Err(Error::HttpStatus)
                }
            );
            assert_eq!(owner.cursor.is_none(), expired);
            assert_eq!(owner.transport.requests.len(), 3);
            assert_eq!(owner.transport.requests[0].0, MachineHttpMethod::Get);
            assert_eq!(owner.transport.requests[1].0, MachineHttpMethod::PostJson);
            assert_eq!(owner.transport.requests[2].0, MachineHttpMethod::Get);
        }
        Ok(())
    }

    #[test]
    fn confirmed_save_release_is_clean_while_generic_release_remains_uncertain()
    -> Result<(), Box<dyn std::error::Error>> {
        fn release_response(
            tenant_id: &TenantId,
            profile_id: &ProfileId,
            status: CoordinatorStatusDto,
        ) -> Result<MachineHttpResponse, serde_json::Error> {
            Ok(MachineHttpResponse::new(
                200,
                serde_json::to_vec(&CoordinatorResponseDto {
                    outcome: CoordinatorOutcomeDto::Released,
                    version: 12,
                    sequence: 14,
                    replayed: false,
                    fencing_token: None,
                    epoch: None,
                    projection: CoordinatorProjectionDto {
                        tenant_id: tenant_id.as_str().to_owned(),
                        profile_id: profile_id.as_str().to_owned(),
                        status,
                        version: 12,
                        sequence: 14,
                        next_epoch: 7,
                        active_session_id: None,
                        active_device_id: None,
                        active_epoch: None,
                        idle_expires_at_ms: None,
                        hard_expires_at_ms: None,
                        drain_deadline_ms: None,
                        pending_launch_intent_id: None,
                        pending_intent_expires_at_ms: None,
                        native_activity: None,
                    },
                })?,
            ))
        }

        fn coordinator(
            status: CoordinatorStatusDto,
        ) -> Result<
            (ControlPlaneCoordinator<SealingMachineHttp>, ProfileLease),
            Box<dyn std::error::Error>,
        > {
            let tenant_id = TenantId::parse("tenant_release_adapter_01")?;
            let profile_id = ProfileId::parse("profile_release_adapter_01")?;
            let device_id = DeviceId::parse("device_release_adapter_01")?;
            let session_id = SessionId::parse("session_release_adapter_01")?;
            let fencing_token = FencingToken::parse("fence_release_adapter_01")?;
            let lease = ProfileLease::issue(
                tenant_id.clone(),
                profile_id.clone(),
                session_id.clone(),
                device_id.clone(),
                7,
                fencing_token.clone(),
            )?;
            Ok((
                ControlPlaneCoordinator {
                    local_current_restore: false,
                    transport: SealingMachineHttp {
                        responses: VecDeque::from([release_response(
                            &tenant_id,
                            &profile_id,
                            status,
                        )?]),
                        requests: Vec::new(),
                    },
                    cursor: Some(CoordinatorCursor {
                        tenant_id,
                        profile_id,
                        device_id,
                        session_id,
                        epoch: 7,
                        fencing_token,
                        version: 11,
                        sequence: 13,
                        timing: ControlPlaneLeaseTiming {
                            idle_expires_at_ms: 30_000,
                            hard_expires_at_ms: 900_000,
                        },
                        pending_heartbeat: None,
                        pending_release: None,
                    }),
                },
                lease,
            ))
        }

        let (mut confirmed, confirmed_lease) = coordinator(CoordinatorStatusDto::Idle)?;
        confirmed.close_confirmed_save(&confirmed_lease)?;
        assert!(confirmed.cursor.is_none());
        let confirmed_request = serde_json::from_slice::<CoordinatorCommandRequestDto>(
            &confirmed.transport.requests[0].2,
        )?;
        assert!(matches!(
            confirmed_request.command,
            CoordinatorCommandDto::Release {
                disposition: CoordinatorReleaseDispositionDto::Clean,
                ..
            }
        ));

        // An unknown response must replay exactly the same request. The
        // returned projection must still describe the confirmed release.
        let (mut retried, retried_lease) = coordinator(CoordinatorStatusDto::Idle)?;
        let reply = retried
            .transport
            .responses
            .pop_front()
            .ok_or("missing reply")?;
        let mut replay: CoordinatorResponseDto = serde_json::from_slice(reply.body())?;
        replay.replayed = true;
        retried.transport.responses.extend([
            MachineHttpResponse::new(503, Vec::new()),
            MachineHttpResponse::new(200, serde_json::to_vec(&replay)?),
        ]);
        retried.close_confirmed_save(&retried_lease)?;
        assert!(retried.cursor.is_none());
        assert_eq!(retried.transport.requests.len(), 2);
        assert_eq!(retried.transport.requests[0], retried.transport.requests[1]);

        // No replay may turn another writer's projection into a clean release.
        let (mut foreign, foreign_lease) = coordinator(CoordinatorStatusDto::Idle)?;
        foreign.transport.responses.clear();
        replay.projection.status = CoordinatorStatusDto::Active;
        replay.projection.active_session_id = Some("session_foreign".to_owned());
        foreign.transport.responses.extend([
            MachineHttpResponse::new(503, Vec::new()),
            MachineHttpResponse::new(200, serde_json::to_vec(&replay)?),
        ]);
        assert_eq!(
            foreign.close_confirmed_save(&foreign_lease),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        assert!(foreign.cursor.is_some());

        // A contradictory first 200 is not permission to mint a second
        // Release. The next explicit recovery must replay the original key.
        let (mut inconsistent, inconsistent_lease) = coordinator(CoordinatorStatusDto::Idle)?;
        let reply = inconsistent
            .transport
            .responses
            .pop_front()
            .ok_or("missing reply")?;
        let mut valid: CoordinatorResponseDto = serde_json::from_slice(reply.body())?;
        let mut invalid = valid.clone();
        invalid.projection.status = CoordinatorStatusDto::Active;
        inconsistent
            .transport
            .responses
            .push_back(MachineHttpResponse::new(200, serde_json::to_vec(&invalid)?));
        assert_eq!(
            inconsistent.close_confirmed_save(&inconsistent_lease),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        assert_eq!(
            inconsistent.heartbeat_lease(&inconsistent_lease),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        valid.replayed = true;
        inconsistent
            .transport
            .responses
            .push_back(MachineHttpResponse::new(200, serde_json::to_vec(&valid)?));
        inconsistent.close_confirmed_save(&inconsistent_lease)?;
        assert!(inconsistent.cursor.is_none());
        assert_eq!(inconsistent.transport.requests.len(), 2);
        assert_eq!(
            inconsistent.transport.requests[0],
            inconsistent.transport.requests[1]
        );

        let (mut refused, refused_lease) = coordinator(CoordinatorStatusDto::Idle)?;
        refused.transport.responses.clear();
        refused
            .transport
            .responses
            .push_back(MachineHttpResponse::new(409, Vec::new()));
        assert_eq!(
            refused.close_confirmed_save(&refused_lease),
            Err(ShippingControlPlaneError::HttpStatus)
        );
        assert_eq!(refused.transport.requests.len(), 1);
        assert!(refused.cursor.is_some());

        // Both replies may be lost. The live cursor must retain the exact
        // Release and reject Renew or a change of disposition until resolved.
        let (mut unknown, unknown_lease) = coordinator(CoordinatorStatusDto::Idle)?;
        let reply = unknown
            .transport
            .responses
            .pop_front()
            .ok_or("missing reply")?;
        let mut replay: CoordinatorResponseDto = serde_json::from_slice(reply.body())?;
        replay.replayed = true;
        unknown.transport.responses.extend([
            MachineHttpResponse::new(503, Vec::new()),
            MachineHttpResponse::new(503, Vec::new()),
        ]);
        assert_eq!(
            unknown.close_confirmed_save(&unknown_lease),
            Err(ShippingControlPlaneError::HttpServerUncertain)
        );
        assert_eq!(
            unknown.heartbeat_lease(&unknown_lease),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        assert_eq!(
            unknown.close_lease(&unknown_lease),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        assert_eq!(unknown.transport.requests.len(), 2);
        unknown
            .transport
            .responses
            .push_back(MachineHttpResponse::new(200, serde_json::to_vec(&replay)?));
        unknown.close_confirmed_save(&unknown_lease)?;
        assert!(unknown.cursor.is_none());
        assert_eq!(unknown.transport.requests.len(), 3);
        assert_eq!(unknown.transport.requests[0], unknown.transport.requests[1]);
        assert_eq!(unknown.transport.requests[1], unknown.transport.requests[2]);

        // An unknown Renew must be resolved before Release can consume the
        // next sequence. A fresh snapshot proves that the replay is current.
        let (mut closing, closing_lease) = coordinator(CoordinatorStatusDto::Idle)?;
        let reply = closing
            .transport
            .responses
            .pop_front()
            .ok_or("missing reply")?;
        let mut released: CoordinatorResponseDto = serde_json::from_slice(reply.body())?;
        let mut renewed = released.clone();
        renewed.outcome = CoordinatorOutcomeDto::HeartbeatAccepted;
        renewed.replayed = true;
        renewed.fencing_token = Some(closing_lease.fencing_token().as_str().to_owned());
        renewed.epoch = Some(closing_lease.epoch());
        renewed.projection.status = CoordinatorStatusDto::Active;
        renewed.projection.next_epoch = 8;
        renewed.projection.active_session_id = Some(closing_lease.session_id().as_str().to_owned());
        renewed.projection.active_device_id = Some(closing_lease.device_id().as_str().to_owned());
        renewed.projection.active_epoch = Some(closing_lease.epoch());
        renewed.projection.idle_expires_at_ms = Some(60_000);
        renewed.projection.hard_expires_at_ms = Some(900_000);
        let mut fresh = renewed.clone();
        fresh.outcome = CoordinatorOutcomeDto::Snapshot;
        fresh.fencing_token = None;
        fresh.epoch = fresh.projection.active_epoch;
        released.version += 1;
        released.sequence += 1;
        released.projection.version = released.version;
        released.projection.sequence = released.sequence;
        closing.transport.responses.extend([
            MachineHttpResponse::new(503, Vec::new()),
            MachineHttpResponse::new(200, serde_json::to_vec(&renewed)?),
            MachineHttpResponse::new(200, serde_json::to_vec(&fresh)?),
            MachineHttpResponse::new(200, serde_json::to_vec(&released)?),
        ]);
        assert_eq!(
            closing.heartbeat_lease(&closing_lease),
            Err(ShippingControlPlaneError::HttpServerUncertain)
        );
        closing.close_confirmed_save(&closing_lease)?;
        assert!(closing.cursor.is_none());
        assert_eq!(closing.transport.requests.len(), 4);
        assert_eq!(closing.transport.requests[0], closing.transport.requests[1]);
        assert_eq!(closing.transport.requests[2].0, MachineHttpMethod::Get);
        let release: CoordinatorCommandRequestDto =
            serde_json::from_slice(&closing.transport.requests[3].2)?;
        assert_eq!(release.sequence, 15);
        assert_eq!(release.expected_version, 12);
        assert!(matches!(
            release.command,
            CoordinatorCommandDto::Release {
                disposition: CoordinatorReleaseDispositionDto::Clean,
                ..
            }
        ));

        let (mut cancelled, cancelled_lease) = coordinator(CoordinatorStatusDto::Idle)?;
        cancelled.close_without_browser_use(&cancelled_lease)?;
        assert!(cancelled.cursor.is_none());
        let cancelled_request = serde_json::from_slice::<CoordinatorCommandRequestDto>(
            &cancelled.transport.requests[0].2,
        )?;
        assert!(matches!(
            cancelled_request.command,
            CoordinatorCommandDto::Release {
                disposition: CoordinatorReleaseDispositionDto::Clean,
                ..
            }
        ));

        // Stale epoch must be rejected before sending any release, including Clean.
        let (mut stale, current_lease) = coordinator(CoordinatorStatusDto::Idle)?;
        let forged_epoch = ProfileLease::issue(
            current_lease.tenant_id().clone(),
            current_lease.profile_id().clone(),
            current_lease.session_id().clone(),
            current_lease.device_id().clone(),
            current_lease.epoch() + 1,
            current_lease.fencing_token().clone(),
        )?;
        assert!(stale.close_without_browser_use(&forged_epoch).is_err());
        assert!(stale.cursor.is_some());
        assert!(stale.transport.requests.is_empty());

        let (mut generic, generic_lease) = coordinator(CoordinatorStatusDto::Uncertain)?;
        generic.close_lease(&generic_lease)?;
        assert!(generic.cursor.is_none());
        let generic_request = serde_json::from_slice::<CoordinatorCommandRequestDto>(
            &generic.transport.requests[0].2,
        )?;
        assert!(matches!(
            generic_request.command,
            CoordinatorCommandDto::Release {
                disposition: CoordinatorReleaseDispositionDto::Uncertain,
                ..
            }
        ));
        Ok(())
    }

    #[test]
    fn enrollment_uses_canonical_projection_and_rechecks_local_device()
    -> Result<(), Box<dyn std::error::Error>> {
        let response = MachineHttpResponse::new(
            200,
            br#"{"tenantId":"tenant_01JBRIDGE","actorId":"actor_01JBRIDGE","profileId":"profile_01JBRIDGE","generationId":"generation_01JBRIDGE","deviceId":"device_01JBRIDGE","launchIntentId":"launch_01JBRIDGE"}"#.to_vec(),
        );
        let mut enrollment = ControlPlaneEnrollment::new(FakeMachineHttp {
            responses: VecDeque::from([response]),
        });
        let result = enrollment.redeem_claim(
            &ClaimUri::parse("profilebridge://claim/claim_01JBRIDGE_FEASIBILITY")?,
            &DeviceId::parse("device_01JBRIDGE")?,
            UnixMillis::new(1),
        )?;
        assert_eq!(result.profile_id().as_str(), "profile_01JBRIDGE");
        assert_eq!(result.generation_id().as_str(), "generation_01JBRIDGE");
        assert_eq!(result.launch_intent_id().as_str(), "launch_01JBRIDGE");
        Ok(())
    }

    #[test]
    fn enrollment_rejects_wrong_machine_binding() -> Result<(), Box<dyn std::error::Error>> {
        let response = MachineHttpResponse::new(
            200,
            br#"{"tenantId":"tenant_01JBRIDGE","actorId":"actor_01JBRIDGE","profileId":"profile_01JBRIDGE","generationId":"generation_01JBRIDGE","deviceId":"device_02JBRIDGE","launchIntentId":"launch_01JBRIDGE"}"#.to_vec(),
        );
        let mut enrollment = ControlPlaneEnrollment::new(FakeMachineHttp {
            responses: VecDeque::from([response]),
        });
        let error = enrollment.redeem_claim(
            &ClaimUri::parse("profilebridge://claim/claim_01JBRIDGE_FEASIBILITY")?,
            &DeviceId::parse("device_01JBRIDGE")?,
            UnixMillis::new(1),
        );
        assert_eq!(error, Err(ShippingControlPlaneError::InvalidResponse));
        Ok(())
    }

    #[test]
    fn sealing_material_uses_live_cursor_authority_and_canonical_route()
    -> Result<(), Box<dyn std::error::Error>> {
        let response = BridgeGenerationWriteAdmissionResponse::approved();
        let mut fixture = SealingFixture::new(MachineHttpResponse::new(
            200,
            serde_json::to_vec(&response)?,
        ))?;
        fixture.request_material()?;

        assert_eq!(fixture.coordinator.transport.requests.len(), 1);
        let (method, path, body) = &fixture.coordinator.transport.requests[0];
        assert_eq!(*method, MachineHttpMethod::PostJson);
        let expected_path = BRIDGE_GENERATION_WRITE_ADMISSION_PATH_TEMPLATE
            .replace("{tenantId}", fixture.tenant_id.as_str())
            .replace("{profileId}", fixture.profile_id.as_str());
        assert_eq!(path, &expected_path);
        let request = serde_json::from_slice::<BridgeGenerationWriteAdmissionRequest>(body)?;
        assert_eq!(
            request.base_generation_id(),
            fixture.base_generation_id.as_str()
        );
        assert_eq!(
            request.generation_id(),
            fixture.candidate_generation_id.as_str()
        );
        assert_eq!(request.plaintext_digest(), "ab".repeat(32));
        assert_eq!(
            request.coordinator_session_id(),
            "session_sealing_adapter_01"
        );
        assert_eq!(
            request.coordinator_fencing_token(),
            "fence_sealing_adapter_01"
        );
        assert_eq!(request.coordinator_epoch(), 7);
        let body_text = String::from_utf8_lossy(body);
        assert!(!body_text.contains("device_sealing_adapter_01"));
        assert!(!body_text.contains("rootKeyVersion"));
        assert!(!body_text.contains("coordinatorVersion"));
        assert!(!body_text.contains("coordinatorSequence"));
        Ok(())
    }

    #[test]
    fn sealing_material_requires_live_exact_cursor_before_transport()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant_id = TenantId::parse("tenant_sealing_no_cursor_01")?;
        let profile_id = ProfileId::parse("profile_sealing_no_cursor_01")?;
        let base_generation_id = GenerationId::parse("generation_sealing_no_cursor_base_01")?;
        let generation_id = GenerationId::parse("generation_sealing_no_cursor_next_01")?;
        let mut coordinator = ControlPlaneCoordinator::new(SealingMachineHttp::default());
        assert_eq!(
            coordinator
                .admit_write(
                    &tenant_id,
                    &profile_id,
                    &base_generation_id,
                    &generation_id,
                    [0; 32],
                )
                .map(|_| ()),
            Err(ShippingControlPlaneError::InvalidResponse)
        );
        assert!(coordinator.transport.requests.is_empty());
        Ok(())
    }

    #[test]
    fn write_admission_rejects_denials_secrets_and_oversized_responses()
    -> Result<(), Box<dyn std::error::Error>> {
        let malformed = [
            br#"{"admitted":false}"#.to_vec(),
            br#"{"admitted":true,"dekHex":"secret"}"#.to_vec(),
            br#"{"admitted":true,"noncePrefixHex":"secret"}"#.to_vec(),
            br#"{"admitted":"yes"}"#.to_vec(),
            br#"{}"#.to_vec(),
            vec![b'x'; MAX_SEALING_MATERIAL_RESPONSE_BYTES + 1],
        ];
        for body in malformed {
            let mut fixture = SealingFixture::new(MachineHttpResponse::new(200, body))?;
            assert_eq!(
                fixture.request_material(),
                Err(ShippingControlPlaneError::InvalidResponse)
            );
        }
        Ok(())
    }

    #[test]
    fn sealing_material_rejects_non_success_without_reclassification()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut fixture = SealingFixture::new(MachineHttpResponse::new(403, b"denied".to_vec()))?;
        assert_eq!(
            fixture.request_material(),
            Err(ShippingControlPlaneError::HttpStatus)
        );
        Ok(())
    }

    #[test]
    fn read_only_reopen_refusals_separate_temporary_failures_from_acl_denials()
    -> Result<(), Box<dyn std::error::Error>> {
        for (status, expected) in [
            (401, ShippingControlPlaneError::HttpStatus),
            (403, ShippingControlPlaneError::HttpStatus),
            (404, ShippingControlPlaneError::HttpStatus),
            (408, ShippingControlPlaneError::HttpServerUncertain),
            (429, ShippingControlPlaneError::HttpServerUncertain),
            (500, ShippingControlPlaneError::HttpServerUncertain),
            (503, ShippingControlPlaneError::HttpServerUncertain),
        ] {
            let mut fixture = SealingFixture::new(MachineHttpResponse::new(
                status,
                b"opaque-untrusted-body".to_vec(),
            ))?;
            assert_eq!(
                fixture
                    .coordinator
                    .download_capability(&fixture.tenant_id, &fixture.profile_id)
                    .err(),
                Some(expected)
            );
            // This classification cannot retry the read or mint another claim.
            assert_eq!(fixture.coordinator.transport.requests.len(), 1);
        }
        Ok(())
    }

    #[test]
    fn signed_reopen_descriptor_admits_streamed_limit_but_never_overflow()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant = TenantId::parse("tenant_sealing_adapter_01")?;
        let profile = ProfileId::parse("profile_sealing_adapter_01")?;
        let generation = GenerationId::parse("generation_sealing_next_01")?;
        let object = canonical_generation_object_key(&tenant, &profile, &generation);
        let url = "https://0123456789abcdef0123456789abcdef.r2.cloudflarestorage.com/profile-generations/tenants/tenant_sealing_adapter_01/profiles/profile_sealing_adapter_01/generations/generation_sealing_next_01.bpgc?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=access%2F20260830%2Fauto%2Fs3%2Faws4_request&X-Amz-Date=20260830T120000Z&X-Amz-Expires=300&X-Amz-SignedHeaders=host&X-Amz-Signature=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let max = encrypted_generation_domain::MAX_STREAM_CONTAINER_BYTES;
        for (size, allowed) in [(max, true), (max + 1, false)] {
            let response = BridgeGenerationDownloadCapabilityResponse::new(
                generation.as_str(),
                &object,
                "aa".repeat(32),
                "bb".repeat(32),
                size,
                url,
                GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS,
            );
            let mut fixture = SealingFixture::new(MachineHttpResponse::new(
                200,
                serde_json::to_vec(&response)?,
            ))?;
            let result = fixture
                .coordinator
                .download_capability(&fixture.tenant_id, &fixture.profile_id);
            if allowed {
                assert_eq!(result?.container_bytes(), max);
            } else {
                assert!(matches!(
                    result,
                    Err(ShippingControlPlaneError::InvalidResponse)
                ));
            }
        }
        Ok(())
    }

    #[test]
    fn reopen_download_uses_live_cursor_and_accepts_only_canonical_descriptor()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant_id = TenantId::parse("tenant_sealing_adapter_01")?;
        let profile_id = ProfileId::parse("profile_sealing_adapter_01")?;
        let generation_id = GenerationId::parse("generation_sealing_next_01")?;
        let object_key = canonical_generation_object_key(&tenant_id, &profile_id, &generation_id);
        let signed_url = "https://0123456789abcdef0123456789abcdef.r2.cloudflarestorage.com/profile-generations/tenants/tenant_sealing_adapter_01/profiles/profile_sealing_adapter_01/generations/generation_sealing_next_01.bpgc?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=access%2F20260830%2Fauto%2Fs3%2Faws4_request&X-Amz-Date=20260830T120000Z&X-Amz-Expires=300&X-Amz-SignedHeaders=host&X-Amz-Signature=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let response = BridgeGenerationDownloadCapabilityResponse::new(
            generation_id.as_str(),
            &object_key,
            "aa".repeat(32),
            "bb".repeat(32),
            4096,
            signed_url,
            GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS,
        );
        let mut fixture = SealingFixture::new(MachineHttpResponse::new(
            200,
            serde_json::to_vec(&response)?,
        ))?;
        let capability = fixture
            .coordinator
            .download_capability(&fixture.tenant_id, &fixture.profile_id)?;
        assert_eq!(capability.generation_id(), &fixture.candidate_generation_id);
        assert_eq!(capability.object_key(), object_key);
        assert_eq!(capability.container_bytes(), 4096);
        assert_eq!(capability.metadata_digest(), [0xaa; 32]);
        assert_eq!(capability.container_digest(), [0xbb; 32]);
        assert_eq!(capability.signed_url(), Some(signed_url));

        let (method, path, body) = &fixture.coordinator.transport.requests[0];
        assert_eq!(*method, MachineHttpMethod::PostJson);
        let expected_path = BRIDGE_PROFILE_GENERATION_DOWNLOAD_CAPABILITY_PATH_TEMPLATE
            .replace("{tenantId}", fixture.tenant_id.as_str())
            .replace("{profileId}", fixture.profile_id.as_str());
        assert_eq!(path, &expected_path);
        let request = serde_json::from_slice::<BridgeGenerationDownloadCapabilityRequest>(body)?;
        assert_eq!(
            request.coordinator_session_id(),
            "session_sealing_adapter_01"
        );
        assert_eq!(
            request.coordinator_fencing_token(),
            "fence_sealing_adapter_01"
        );
        assert_eq!(request.coordinator_epoch(), 7);
        let body_text = String::from_utf8_lossy(body);
        for forbidden in [
            "generationId",
            "objectKey",
            "metadataDigest",
            "containerDigest",
        ] {
            assert!(!body_text.contains(forbidden));
        }
        Ok(())
    }

    #[test]
    fn historical_candidate_get_is_read_only_server_selected_and_fresh_fenced()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant_id = TenantId::parse("tenant_sealing_adapter_01")?;
        let profile_id = ProfileId::parse("profile_sealing_adapter_01")?;
        let historical_id = GenerationId::parse("generation_old_cold_probe_01")?;
        let key = canonical_generation_object_key(&tenant_id, &profile_id, &historical_id);
        let signed_url = "https://0123456789abcdef0123456789abcdef.r2.cloudflarestorage.com/profile-generations/tenants/tenant_sealing_adapter_01/profiles/profile_sealing_adapter_01/generations/generation_old_cold_probe_01.bpgc?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=access%2F20260830%2Fauto%2Fs3%2Faws4_request&X-Amz-Date=20260830T120000Z&X-Amz-Expires=300&X-Amz-SignedHeaders=host&X-Amz-Signature=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let response = BridgeGenerationDownloadCapabilityResponse::new(
            historical_id.as_str(),
            &key,
            "aa".repeat(32),
            "bb".repeat(32),
            4096,
            signed_url,
            GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS,
        );
        let mut fixture = SealingFixture::new(MachineHttpResponse::new(
            200,
            serde_json::to_vec(&response)?,
        ))?;
        let candidate = fixture
            .coordinator
            .verified_predecessor_capability(&fixture.tenant_id, &fixture.profile_id)?
            .ok_or("historical candidate missing")?;
        assert_eq!(candidate.generation_id(), &historical_id);
        assert_eq!(candidate.object_key(), key);
        assert_eq!(candidate.container_digest(), [0xbb; 32]);
        let (method, path, body) = &fixture.coordinator.transport.requests[0];
        assert_eq!(*method, MachineHttpMethod::PostJson);
        let expected_path =
            control_plane_contract::generation_reopen_api::BRIDGE_PROFILE_GENERATION_PREDECESSOR_DOWNLOAD_PATH_TEMPLATE
                .replace("{tenantId}", tenant_id.as_str())
                .replace("{profileId}", profile_id.as_str());
        assert_eq!(path, &expected_path);
        let request = serde_json::from_slice::<BridgeGenerationDownloadCapabilityRequest>(body)?;
        assert_eq!(
            request.coordinator_session_id(),
            "session_sealing_adapter_01"
        );
        assert_eq!(
            request.coordinator_fencing_token(),
            "fence_sealing_adapter_01"
        );
        assert_eq!(request.coordinator_epoch(), 7);
        assert!(!String::from_utf8_lossy(body).contains("generationId"));
        assert!(!String::from_utf8_lossy(body).contains("objectKey"));
        assert!(!String::from_utf8_lossy(body).contains("keyId"));

        let mut no_claim = ControlPlaneCoordinator::new(SealingMachineHttp::default());
        assert!(matches!(
            no_claim.verified_predecessor_capability(&tenant_id, &profile_id),
            Err(ShippingControlPlaneError::InvalidResponse)
        ));
        assert!(no_claim.transport.requests.is_empty());
        Ok(())
    }

    #[test]
    fn reopen_requires_exact_cursor_before_transport() -> Result<(), Box<dyn std::error::Error>> {
        let tenant_id = TenantId::parse("tenant_reopen_no_cursor_01")?;
        let profile_id = ProfileId::parse("profile_reopen_no_cursor_01")?;
        let mut coordinator = ControlPlaneCoordinator::new(SealingMachineHttp::default());
        assert!(matches!(
            coordinator.download_capability(&tenant_id, &profile_id),
            Err(ShippingControlPlaneError::InvalidResponse)
        ));
        assert!(coordinator.transport.requests.is_empty());
        Ok(())
    }

    #[test]
    fn signed_r2_get_url_is_fail_closed() {
        let good = "https://0123456789abcdef0123456789abcdef.r2.cloudflarestorage.com/bucket/object?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=x&X-Amz-Date=20260830T120000Z&X-Amz-Expires=300&X-Amz-SignedHeaders=host&X-Amz-Signature=abc";
        assert!(valid_signed_r2_get_url(good));
        for bad in [
            good.replacen("https://", "http://", 1),
            good.replacen(".r2.cloudflarestorage.com", ".example.com", 1),
            format!("{good}#fragment"),
            good.replacen("X-Amz-Signature=abc", "signature=abc", 1),
            good.replacen(
                "0123456789abcdef0123456789abcdef",
                "ABCDEF0123456789ABCDEF0123456789",
                1,
            ),
        ] {
            assert!(!valid_signed_r2_get_url(&bad));
        }
    }
}
