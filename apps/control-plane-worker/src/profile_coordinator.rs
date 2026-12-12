use crate::profile_generation_successor_ingress::initialization::{
    commit_authority_digest, execute_fenced_initial_commit, failure as initial_generation_failure,
};
use application_ports::device_generation_commit::{
    DeviceGenerationCommitError, DeviceGenerationCommitErrorClass, DeviceGenerationCommitRequest,
};
use application_ports::profile_generation_successor::{
    ProfileGenerationSuccessorCommitError, ProfileGenerationSuccessorCommitErrorClass,
    ProfileGenerationSuccessorCommitOutcome, ProfileGenerationSuccessorCommitPort,
    ProfileGenerationSuccessorCommitRequest,
};
use cloudflare_adapters::d1_device_generation_commit::{
    D1DeviceGenerationCommitJournal, DeviceGenerationCommitJournalOutcome,
};
use cloudflare_adapters::d1_profile_generation_successor::D1ProfileGenerationSuccessorCommitJournal;
use cloudflare_adapters::device_generation_commit_runtime::{
    DEVICE_GENERATION_COMMIT_PATH, DeviceGenerationCommitInternalErrorClass,
    DeviceGenerationCommitInternalErrorResponse, DeviceGenerationCommitInternalOutcome,
    DeviceGenerationCommitInternalRequest, DeviceGenerationCommitInternalResponse,
};
use cloudflare_adapters::profile_coordinator::{
    CoordinatorAdapterError, CoordinatorProjection, StoredCoordinatorCommand,
    StoredCoordinatorDocument, StoredCoordinatorEnvelope, outcome_name,
};
use cloudflare_adapters::profile_generation_successor_runtime::{
    INITIAL_COMMIT_PATH, InitialCommitInternalRequest, PROFILE_GENERATION_SUCCESSOR_COMMIT_PATH,
    PROFILE_GENERATION_WRITER_AUTHORITY_PATH, ProfileGenerationSuccessorInternalErrorClass,
    ProfileGenerationSuccessorInternalErrorResponse, ProfileGenerationSuccessorInternalOutcome,
    ProfileGenerationSuccessorInternalRequest, ProfileGenerationSuccessorInternalResponse,
    ProfileGenerationWriterAuthorityInternalRequest,
    ProfileGenerationWriterAuthorityInternalResponse,
};
use control_plane_contract::D1_CATALOG_BINDING;
use profile_platform_primitives::{
    ActorId, DeviceId, FencingToken, ProfileId, SessionId, TenantId, UnixMillis,
};
use serde::{Deserialize, Serialize};
use session_domain::coordinator::{
    CoordinatorCommand, CoordinatorConfig, CoordinatorOutcome, CoordinatorStatus,
    ProfileCoordinatorState,
};
use worker::{
    Date, DateInit, DurableObject, Env, Error, Method, Request, Response, Result, ScheduledTime,
    State, durable_object,
};

const STORAGE_KEY: &str = "profile-coordinator-v1";
const GENERATION_COMMIT_GATE_KEY: &str = "profile-generation-commit-gate-v1";
const GATE_ALARM_RETRY_MS: u64 = 1_000;
const IDLE_TIMEOUT_MS: u64 = 30_000;
const HARD_TIMEOUT_MS: u64 = 900_000;
const DRAIN_TIMEOUT_MS: u64 = 60_000;

#[durable_object]
pub struct ProfileCoordinator {
    state: State,
    env: Env,
}

impl DurableObject for ProfileCoordinator {
    fn new(state: State, env: Env) -> Self {
        Self { state, env }
    }

    async fn fetch(&self, mut request: Request) -> Result<Response> {
        match (request.method(), request.path().as_str()) {
            (Method::Post, "/snapshot") => self.snapshot(&mut request).await,
            (Method::Post, "/command") => self.command(&mut request).await,
            (Method::Post, DEVICE_GENERATION_COMMIT_PATH) => {
                self.generation_commit(&mut request).await
            }
            (Method::Post, PROFILE_GENERATION_WRITER_AUTHORITY_PATH) => {
                self.profile_generation_writer_authority(&mut request).await
            }
            (Method::Post, PROFILE_GENERATION_SUCCESSOR_COMMIT_PATH) => {
                self.profile_generation_successor(&mut request).await
            }
            (Method::Post, INITIAL_COMMIT_PATH) => {
                self.profile_initial_generation_commit(&mut request).await
            }
            _ => Response::error("Not Found", 404),
        }
    }

    async fn alarm(&self) -> Result<Response> {
        if let Some(gate) = self.load_generation_commit_gate().await? {
            if let Some(initial) = gate.initial_commit {
                let response = self.apply_initial_generation_commit(initial).await?;
                // Retain the exact reservation after any uncertain or
                // inconsistent result. Never synthesize a fresh generation.
                if self.load_generation_commit_gate().await?.is_some() {
                    schedule_gate_retry_alarm(&self.state).await?;
                }
                return Ok(response);
            }
            schedule_gate_retry_alarm(&self.state).await?;
            return Response::ok("generation commit reserved");
        }
        let Some(mut document) = self
            .state
            .storage()
            .get::<StoredCoordinatorDocument>(STORAGE_KEY)
            .await?
        else {
            return Response::ok("no coordinator state");
        };
        let state = document.replay().map_err(adapter_error)?;
        let sequence = state
            .last_sequence()
            .checked_add(1)
            .ok_or_else(|| Error::RustError("coordinator sequence overflow".to_owned()))?;
        let envelope = StoredCoordinatorEnvelope::new(
            format!("alarm_{sequence:020}"),
            sequence,
            state.version().value(),
            StoredCoordinatorCommand::Tick {
                now_ms: Date::now().as_millis(),
            },
        );
        let applied = document.apply(envelope).map_err(adapter_error)?;
        if applied.appended() {
            self.state.storage().put(STORAGE_KEY, &document).await?;
        }
        schedule_alarm(&self.state, applied.next_alarm_at()).await?;
        Response::from_json(&CoordinatorObjectResponse::from_applied(&applied))
    }
}

impl ProfileCoordinator {
    async fn snapshot(&self, request: &mut Request) -> Result<Response> {
        let body = request.json::<CoordinatorSnapshotOwned>().await?;
        let tenant_id = TenantId::parse(body.tenant_id).map_err(identifier_error)?;
        let profile_id = ProfileId::parse(body.profile_id).map_err(identifier_error)?;
        let document = self.load_document(&tenant_id, &profile_id).await?;
        let mut projection = document.projection().map_err(adapter_error)?;
        // An alarm may be delayed by a reserved Commit. Never present an
        // expired native report as evidence of a currently open browser.
        let now = Date::now().as_millis();
        if projection
            .idle_expires_at_ms
            .is_none_or(|deadline| deadline <= now)
            || projection
                .hard_expires_at_ms
                .is_none_or(|deadline| deadline <= now)
            || projection
                .drain_deadline_ms
                .is_some_and(|deadline| deadline <= now)
        {
            projection.native_activity = None;
        }
        Response::from_json(&CoordinatorObjectResponse::from_snapshot(projection))
    }

    async fn command(&self, request: &mut Request) -> Result<Response> {
        let body = request.json::<CoordinatorInternalCommandOwned>().await?;
        let tenant_id = TenantId::parse(body.tenant_id).map_err(identifier_error)?;
        let profile_id = ProfileId::parse(body.profile_id).map_err(identifier_error)?;
        let mut document = self.load_document(&tenant_id, &profile_id).await?;
        let gate = self.load_generation_commit_gate().await?;
        if let Some(gate) = &gate {
            let envelope = body.envelope.to_domain().map_err(adapter_error)?;
            let coordinator = document.replay().map_err(adapter_error)?;
            if !gate.allows_initial_renewal(&coordinator, envelope.command()) {
                return coordinator_busy();
            }
        }
        if let Some(binding) = body.machine_release {
            let actor = ActorId::parse(binding.actor_id).map_err(identifier_error)?;
            let device = DeviceId::parse(binding.device_id).map_err(identifier_error)?;
            let command = body.envelope.to_domain().map_err(adapter_error)?;
            match command.command() {
                CoordinatorCommand::Release { session_id, .. }
                    if document.last_claim_session_matches(&actor, &device, session_id) => {}
                _ => return Response::error("Not Found", 404),
            }
        }
        let applied = match document.apply(body.envelope) {
            Ok(value) => value,
            Err(error) => return coordinator_conflict(error),
        };
        if applied.appended() {
            self.state.storage().put(STORAGE_KEY, &document).await?;
        }
        // Renewal of the already-reserved initial writer must not replace
        // the recovery alarm. Completion restores the latest lease deadline.
        if gate.is_none() {
            schedule_alarm(&self.state, applied.next_alarm_at()).await?;
        }
        Response::from_json(&CoordinatorObjectResponse::from_applied(&applied))
    }

    async fn generation_commit(&self, request: &mut Request) -> Result<Response> {
        let internal = match request
            .json::<DeviceGenerationCommitInternalRequest>()
            .await
        {
            Ok(value) => value,
            Err(_) => return generation_commit_error(device_integrity_failure()),
        };
        let authority_digest = internal.authority_digest();
        let existing_gate = self.load_generation_commit_gate().await?;
        let observed_at = existing_gate.as_ref().map_or_else(
            || UnixMillis::new(Date::now().as_millis()),
            |gate| UnixMillis::new(gate.authorized_at_ms),
        );
        let (actor, commit) = match internal.into_domain(observed_at) {
            Ok(value) => value,
            Err(error) => return generation_commit_error(error),
        };

        let document = self
            .load_document(actor.tenant_scope().tenant_id(), commit.profile_id())
            .await?;
        let coordinator = match document.replay() {
            Ok(value) => value,
            Err(error) => return generation_commit_error(device_adapter_integrity(error)),
        };

        match existing_gate {
            Some(gate) => {
                if !gate.matches(&authority_digest, commit.object().generation_id().as_str()) {
                    return generation_commit_error(device_version_conflict());
                }
                if let Err(error) = validate_device_generation_commit_authority(
                    &coordinator,
                    &commit,
                    UnixMillis::new(gate.authorized_at_ms),
                ) {
                    return generation_commit_error(error);
                }
            }
            None => {
                if let Err(error) =
                    validate_device_generation_commit_authority(&coordinator, &commit, observed_at)
                {
                    return generation_commit_error(error);
                }
                let gate = StoredGenerationCommitGate::new(
                    authority_digest,
                    commit.object().generation_id().as_str(),
                    observed_at,
                );
                self.state
                    .storage()
                    .put(GENERATION_COMMIT_GATE_KEY, &gate)
                    .await?;
            }
        }

        let journal = D1DeviceGenerationCommitJournal::new(self.env.d1(D1_CATALOG_BINDING)?);
        let outcome = journal.apply(&actor, &commit).await;
        match outcome {
            Ok(DeviceGenerationCommitJournalOutcome::Applied) => {
                self.clear_generation_commit_gate().await?;
                Response::from_json(&DeviceGenerationCommitInternalResponse {
                    outcome: DeviceGenerationCommitInternalOutcome::Activated,
                })
            }
            Ok(DeviceGenerationCommitJournalOutcome::ExactReplay) => {
                self.clear_generation_commit_gate().await?;
                Response::from_json(&DeviceGenerationCommitInternalResponse {
                    outcome: DeviceGenerationCommitInternalOutcome::AlreadyActive,
                })
            }
            Err(error) => {
                if generation_commit_failure_releases_gate(error.class()) {
                    self.clear_generation_commit_gate().await?;
                } else {
                    schedule_gate_retry_alarm(&self.state).await?;
                }
                generation_commit_error(error)
            }
        }
    }

    async fn profile_generation_writer_authority(&self, request: &mut Request) -> Result<Response> {
        if self.load_generation_commit_gate().await?.is_some() {
            return profile_successor_error(profile_successor_version_conflict());
        }
        let internal = match request
            .json::<ProfileGenerationWriterAuthorityInternalRequest>()
            .await
        {
            Ok(value) => value,
            Err(_) => return profile_successor_error(profile_successor_integrity()),
        };
        let (actor, authority) = match internal.into_domain() {
            Ok(value) => value,
            Err(error) => return profile_successor_error(error),
        };
        let document = self
            .load_document(actor.tenant_scope().tenant_id(), authority.profile_id())
            .await?;
        let coordinator = match document.replay() {
            Ok(value) => value,
            Err(error) => {
                return profile_successor_error(profile_successor_adapter_integrity(error));
            }
        };
        let provenance_matches = match document.active_claim_matches(
            actor.actor_id(),
            authority.device_id(),
            authority.session_id(),
        ) {
            Ok(value) => value,
            Err(error) => {
                return profile_successor_error(profile_successor_adapter_integrity(error));
            }
        };
        if !provenance_matches {
            return profile_successor_error(profile_successor_stale_authority());
        }
        let observed_at = UnixMillis::new(Date::now().as_millis());
        if !coordinator_generation_authority_is_live(
            &coordinator,
            authority.device_id(),
            authority.session_id(),
            authority.epoch(),
            authority.fencing_token(),
            coordinator.version().value(),
            coordinator.last_sequence(),
            observed_at,
        ) {
            return profile_successor_error(profile_successor_stale_authority());
        }
        Response::from_json(&ProfileGenerationWriterAuthorityInternalResponse {
            coordinator_version: coordinator.version().value(),
            coordinator_sequence: coordinator.last_sequence(),
        })
    }

    async fn profile_initial_generation_commit(&self, request: &mut Request) -> Result<Response> {
        let internal = request.json::<InitialCommitInternalRequest>().await?;
        self.apply_initial_generation_commit(internal).await
    }

    async fn apply_initial_generation_commit(
        &self,
        internal: InitialCommitInternalRequest,
    ) -> Result<Response> {
        use use_cases::generations::GenerationOperationError as E;
        let (actor, authority, command) = match internal.clone().into_domain() {
            Ok(value) => value,
            Err(_) => return Response::error("Invalid initial commit", 400),
        };
        let digest = commit_authority_digest(&actor, &authority, &command)?;
        let existing_gate = self.load_generation_commit_gate().await?;
        let observed_at = existing_gate.as_ref().map_or_else(
            || UnixMillis::new(Date::now().as_millis()),
            |gate| UnixMillis::new(gate.authorized_at_ms),
        );
        let tenant_id = actor.tenant_scope().tenant_id().clone();
        let document = self
            .load_document(&tenant_id, authority.profile_id())
            .await?;
        let coordinator = document.replay().map_err(adapter_error)?;
        let provenance = document
            .active_claim_matches(
                actor.actor_id(),
                authority.device_id(),
                authority.session_id(),
            )
            .map_err(adapter_error)?;
        if !provenance {
            return initial_generation_failure(&actor, E::VersionConflict);
        }
        match existing_gate {
            Some(gate) => {
                // A reserved initial Commit was proven live before its
                // reservation. Only exact renewals may advance the cursor
                // while this gate exists. Never reject the identical
                // reserved Commit merely because that owner renewed.
                if gate.initial_commit.is_none()
                    || !gate.matches(&digest, command.generation_id())
                    || !coordinator.active_lease().is_some_and(|lease| {
                        lease.device_id() == authority.device_id()
                            && lease.accepts_writer(
                                authority.session_id(),
                                authority.epoch(),
                                authority.fencing_token(),
                            )
                    })
                {
                    return initial_generation_failure(&actor, E::VersionConflict);
                }
            }
            None => {
                if !coordinator_generation_authority_is_live(
                    &coordinator,
                    authority.device_id(),
                    authority.session_id(),
                    authority.epoch(),
                    authority.fencing_token(),
                    coordinator.version().value(),
                    coordinator.last_sequence(),
                    observed_at,
                ) {
                    return initial_generation_failure(&actor, E::VersionConflict);
                }
                let mut gate = StoredGenerationCommitGate::new(
                    digest.clone(),
                    command.generation_id(),
                    observed_at,
                );
                gate.initial_commit = Some(internal);
                self.state
                    .storage()
                    .put(GENERATION_COMMIT_GATE_KEY, &gate)
                    .await?;
            }
        }

        match execute_fenced_initial_commit(&self.env, &actor, &authority, &command).await {
            Ok(receipt) => {
                self.finish_initial_commit_gate(&digest, &tenant_id, authority.profile_id())
                    .await?;
                let mut response = Response::from_json(&receipt)?;
                response.headers_mut().set("cache-control", "no-store")?;
                Ok(response)
            }
            Err(error) => {
                if matches!(
                    error,
                    E::NotFound
                        | E::InvalidRequest
                        | E::VersionConflict
                        | E::InvalidState
                        | E::Conflict
                ) {
                    self.finish_initial_commit_gate(&digest, &tenant_id, authority.profile_id())
                        .await?;
                } else {
                    schedule_gate_retry_alarm(&self.state).await?;
                }
                initial_generation_failure(&actor, error)
            }
        }
    }

    async fn finish_initial_commit_gate(
        &self,
        digest: &str,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
    ) -> Result<()> {
        // A delayed exact replay may finish after another request has
        // already resolved its reservation. Never delete a different gate.
        if self
            .load_generation_commit_gate()
            .await?
            .is_some_and(|gate| gate.initial_commit.is_some() && gate.authority_digest == digest)
        {
            self.clear_generation_commit_gate().await?;
            let coordinator = self
                .load_document(tenant_id, profile_id)
                .await?
                .replay()
                .map_err(adapter_error)?;
            let deadline = coordinator.active_lease().map(|lease| {
                let deadline = lease.idle_expires_at().min(lease.hard_expires_at());
                coordinator
                    .drain_deadline()
                    .map_or(deadline, |drain| deadline.min(drain))
            });
            // An alarm may be the recovery caller; restore the normal
            // lease deadline even if it is already due.
            schedule_alarm(&self.state, deadline).await?;
        }
        Ok(())
    }

    async fn profile_generation_successor(&self, request: &mut Request) -> Result<Response> {
        let internal = match request
            .json::<ProfileGenerationSuccessorInternalRequest>()
            .await
        {
            Ok(value) => value,
            Err(_) => return profile_successor_error(profile_successor_integrity()),
        };
        let authority_digest = internal.authority_digest();
        let existing_gate = self.load_generation_commit_gate().await?;
        let observed_at = existing_gate.as_ref().map_or_else(
            || UnixMillis::new(Date::now().as_millis()),
            |gate| UnixMillis::new(gate.authorized_at_ms),
        );
        let (actor, commit) = match internal.into_domain(observed_at) {
            Ok(value) => value,
            Err(error) => return profile_successor_error(error),
        };

        let document = self
            .load_document(actor.tenant_scope().tenant_id(), commit.profile_id())
            .await?;
        let coordinator = match document.replay() {
            Ok(value) => value,
            Err(error) => {
                return profile_successor_error(profile_successor_adapter_integrity(error));
            }
        };
        let provenance_matches = match document.active_claim_matches(
            actor.actor_id(),
            commit.device_id(),
            commit.coordinator().session_id(),
        ) {
            Ok(value) => value,
            Err(error) => {
                return profile_successor_error(profile_successor_adapter_integrity(error));
            }
        };
        if !provenance_matches {
            return profile_successor_error(profile_successor_stale_authority());
        }

        match existing_gate {
            Some(gate) => {
                if !gate.matches(&authority_digest, commit.object().generation_id().as_str()) {
                    return profile_successor_error(profile_successor_version_conflict());
                }
                if let Err(error) = validate_profile_successor_authority(
                    &coordinator,
                    &commit,
                    UnixMillis::new(gate.authorized_at_ms),
                ) {
                    return profile_successor_error(error);
                }
            }
            None => {
                if let Err(error) =
                    validate_profile_successor_authority(&coordinator, &commit, observed_at)
                {
                    return profile_successor_error(error);
                }
                let gate = StoredGenerationCommitGate::new(
                    authority_digest,
                    commit.object().generation_id().as_str(),
                    observed_at,
                );
                self.state
                    .storage()
                    .put(GENERATION_COMMIT_GATE_KEY, &gate)
                    .await?;
            }
        }

        let journal =
            D1ProfileGenerationSuccessorCommitJournal::new(self.env.d1(D1_CATALOG_BINDING)?);
        let outcome = journal
            .commit_profile_generation_successor(&actor, &commit)
            .await;
        match outcome {
            Ok(ProfileGenerationSuccessorCommitOutcome::Activated) => {
                self.clear_generation_commit_gate().await?;
                Response::from_json(&ProfileGenerationSuccessorInternalResponse {
                    outcome: ProfileGenerationSuccessorInternalOutcome::Activated,
                })
            }
            Ok(ProfileGenerationSuccessorCommitOutcome::AlreadyActive) => {
                self.clear_generation_commit_gate().await?;
                Response::from_json(&ProfileGenerationSuccessorInternalResponse {
                    outcome: ProfileGenerationSuccessorInternalOutcome::AlreadyActive,
                })
            }
            Err(error) => {
                if profile_successor_failure_releases_gate(error.class()) {
                    self.clear_generation_commit_gate().await?;
                } else {
                    schedule_gate_retry_alarm(&self.state).await?;
                }
                profile_successor_error(error)
            }
        }
    }

    async fn load_generation_commit_gate(&self) -> Result<Option<StoredGenerationCommitGate>> {
        self.state
            .storage()
            .get::<StoredGenerationCommitGate>(GENERATION_COMMIT_GATE_KEY)
            .await
    }

    async fn clear_generation_commit_gate(&self) -> Result<()> {
        let _ = self
            .state
            .storage()
            .delete(GENERATION_COMMIT_GATE_KEY)
            .await?;
        Ok(())
    }

    async fn load_document(
        &self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
    ) -> Result<StoredCoordinatorDocument> {
        if let Some(document) = self
            .state
            .storage()
            .get::<StoredCoordinatorDocument>(STORAGE_KEY)
            .await?
        {
            document
                .ensure_identity(tenant_id, profile_id)
                .map_err(adapter_error)?;
            return Ok(document);
        }
        Ok(StoredCoordinatorDocument::new(
            tenant_id,
            profile_id,
            CoordinatorConfig::new(IDLE_TIMEOUT_MS, HARD_TIMEOUT_MS, DRAIN_TIMEOUT_MS)
                .map_err(domain_error)?,
        ))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct StoredGenerationCommitGate {
    authority_digest: String,
    generation_id: String,
    authorized_at_ms: u64,
    // Existing successor/job reservations need no initial command payload.
    // The DRAFT reservation must retain its exact replay input across crash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    initial_commit: Option<InitialCommitInternalRequest>,
}

impl StoredGenerationCommitGate {
    fn new(authority_digest: String, generation_id: &str, authorized_at: UnixMillis) -> Self {
        Self {
            authority_digest,
            generation_id: generation_id.to_owned(),
            authorized_at_ms: authorized_at.value(),
            initial_commit: None,
        }
    }

    /// First-generation D1 initialization does not consume a moving
    /// coordinator sequence. Only the exact existing live writer may renew
    /// during its reservation. Release, claim and timeout remain excluded.
    fn allows_initial_renewal(
        &self,
        coordinator: &ProfileCoordinatorState,
        command: &CoordinatorCommand,
    ) -> bool {
        let Some(initial) = &self.initial_commit else {
            return false;
        };
        let Ok((_, authority, _)) = initial.clone().into_domain() else {
            return false;
        };
        let CoordinatorCommand::RenewLease {
            session_id,
            epoch,
            fencing_token,
            now,
            ..
        } = command
        else {
            return false;
        };
        session_id == authority.session_id()
            && *epoch == authority.epoch()
            && fencing_token == authority.fencing_token()
            && coordinator_generation_authority_is_live(
                coordinator,
                authority.device_id(),
                session_id,
                *epoch,
                fencing_token,
                coordinator.version().value(),
                coordinator.last_sequence(),
                *now,
            )
    }

    fn matches(&self, authority_digest: &str, generation_id: &str) -> bool {
        self.authority_digest == authority_digest && self.generation_id == generation_id
    }
}

fn validate_device_generation_commit_authority(
    coordinator: &ProfileCoordinatorState,
    request: &DeviceGenerationCommitRequest,
    authorized_at: UnixMillis,
) -> core::result::Result<(), DeviceGenerationCommitError> {
    if coordinator_generation_authority_is_live(
        coordinator,
        request.device_id(),
        request.coordinator().session_id(),
        request.coordinator().epoch(),
        request.coordinator().fencing_token(),
        request.coordinator().coordinator_version(),
        request.coordinator().coordinator_sequence(),
        authorized_at,
    ) {
        Ok(())
    } else {
        Err(device_stale_authority())
    }
}

fn validate_profile_successor_authority(
    coordinator: &ProfileCoordinatorState,
    request: &ProfileGenerationSuccessorCommitRequest,
    authorized_at: UnixMillis,
) -> core::result::Result<(), ProfileGenerationSuccessorCommitError> {
    if coordinator_generation_authority_is_live(
        coordinator,
        request.device_id(),
        request.coordinator().session_id(),
        request.coordinator().epoch(),
        request.coordinator().fencing_token(),
        request.coordinator().coordinator_version(),
        request.coordinator().coordinator_sequence(),
        authorized_at,
    ) {
        Ok(())
    } else {
        Err(profile_successor_stale_authority())
    }
}

#[allow(clippy::too_many_arguments)]
fn coordinator_generation_authority_is_live(
    coordinator: &ProfileCoordinatorState,
    device_id: &DeviceId,
    session_id: &SessionId,
    epoch: u64,
    fencing_token: &FencingToken,
    coordinator_version: u64,
    coordinator_sequence: u64,
    authorized_at: UnixMillis,
) -> bool {
    if !matches!(
        coordinator.status(),
        CoordinatorStatus::Active | CoordinatorStatus::Draining
    ) || coordinator.version().value() != coordinator_version
        || coordinator.last_sequence() != coordinator_sequence
        || authorized_at < coordinator.last_observed_at()
    {
        return false;
    }
    let Some(lease) = coordinator.active_lease() else {
        return false;
    };
    if lease.device_id() != device_id
        || !lease.accepts_writer(session_id, epoch, fencing_token)
        || authorized_at >= lease.idle_expires_at()
        || authorized_at >= lease.hard_expires_at()
    {
        return false;
    }
    if coordinator.status() == CoordinatorStatus::Draining
        && coordinator
            .drain_deadline()
            .is_none_or(|deadline| authorized_at >= deadline)
    {
        return false;
    }
    true
}

#[derive(Deserialize)]
struct CoordinatorSnapshotOwned {
    tenant_id: String,
    profile_id: String,
}

#[derive(Deserialize)]
struct CoordinatorInternalCommandOwned {
    tenant_id: String,
    profile_id: String,
    envelope: StoredCoordinatorEnvelope,
    machine_release: Option<MachineReleaseBinding>,
}

#[derive(Deserialize)]
struct MachineReleaseBinding {
    actor_id: String,
    device_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct CoordinatorObjectResponse {
    outcome: String,
    version: u64,
    sequence: u64,
    replayed: bool,
    fencing_token: Option<String>,
    epoch: Option<u64>,
    projection: CoordinatorProjection,
}

impl CoordinatorObjectResponse {
    fn from_snapshot(projection: CoordinatorProjection) -> Self {
        Self {
            outcome: "snapshot".to_owned(),
            version: projection.version,
            sequence: projection.sequence,
            replayed: true,
            fencing_token: None,
            epoch: projection.active_epoch,
            projection,
        }
    }

    fn from_applied(
        applied: &cloudflare_adapters::profile_coordinator::CoordinatorApplied,
    ) -> Self {
        let (fencing_token, epoch) = match applied.decision().outcome() {
            CoordinatorOutcome::LeaseClaimed { lease } => (
                Some(lease.fencing_token().as_str().to_owned()),
                Some(lease.epoch()),
            ),
            _ => (None, None),
        };
        Self {
            outcome: outcome_name(applied.decision().outcome()).to_owned(),
            version: applied.decision().version().value(),
            sequence: applied.decision().sequence(),
            replayed: !applied.appended(),
            fencing_token,
            epoch,
            projection: applied.projection().clone(),
        }
    }
}

async fn schedule_alarm(state: &State, deadline: Option<UnixMillis>) -> Result<()> {
    match deadline {
        Some(deadline) => {
            let date = Date::new(DateInit::Millis(deadline.value()));
            state
                .storage()
                .set_alarm(ScheduledTime::new(date.into()))
                .await
        }
        None => state.storage().delete_alarm().await,
    }
}

async fn schedule_gate_retry_alarm(state: &State) -> Result<()> {
    let retry_at = Date::now()
        .as_millis()
        .checked_add(GATE_ALARM_RETRY_MS)
        .ok_or_else(|| Error::RustError("generation commit alarm overflow".to_owned()))?;
    let date = Date::new(DateInit::Millis(retry_at));
    state
        .storage()
        .set_alarm(ScheduledTime::new(date.into()))
        .await
}

fn coordinator_busy() -> Result<Response> {
    Response::from_json(&CoordinatorErrorResponse { code: "conflict" })
        .map(|response| response.with_status(409))
}

fn coordinator_conflict(error: CoordinatorAdapterError) -> Result<Response> {
    let code = match error {
        CoordinatorAdapterError::TenantMismatch | CoordinatorAdapterError::ProfileMismatch => 404,
        CoordinatorAdapterError::Identifier(_) | CoordinatorAdapterError::ZeroVersion(_) => 400,
        CoordinatorAdapterError::Domain(_) | CoordinatorAdapterError::JournalCapacityExceeded => {
            409
        }
    };
    Response::from_json(&CoordinatorErrorResponse {
        code: if code == 404 {
            "not_found"
        } else if code == 400 {
            "invalid_request"
        } else {
            "conflict"
        },
    })
    .map(|response| response.with_status(code))
}

fn generation_commit_failure_releases_gate(class: DeviceGenerationCommitErrorClass) -> bool {
    matches!(
        class,
        DeviceGenerationCommitErrorClass::StaleAuthority
            | DeviceGenerationCommitErrorClass::VersionConflict
    )
}

fn profile_successor_failure_releases_gate(
    class: ProfileGenerationSuccessorCommitErrorClass,
) -> bool {
    matches!(
        class,
        ProfileGenerationSuccessorCommitErrorClass::StaleAuthority
            | ProfileGenerationSuccessorCommitErrorClass::VersionConflict
    )
}

fn generation_commit_error(error: DeviceGenerationCommitError) -> Result<Response> {
    let (status, class) = match error.class() {
        DeviceGenerationCommitErrorClass::StaleAuthority => (
            409,
            DeviceGenerationCommitInternalErrorClass::StaleAuthority,
        ),
        DeviceGenerationCommitErrorClass::VersionConflict => (
            409,
            DeviceGenerationCommitInternalErrorClass::VersionConflict,
        ),
        DeviceGenerationCommitErrorClass::IntegrityFailure => (
            500,
            DeviceGenerationCommitInternalErrorClass::IntegrityFailure,
        ),
        DeviceGenerationCommitErrorClass::DependencyUnavailable => (
            503,
            DeviceGenerationCommitInternalErrorClass::DependencyUnavailable,
        ),
    };
    Response::from_json(&DeviceGenerationCommitInternalErrorResponse { class })
        .map(|response| response.with_status(status))
}

fn profile_successor_error(error: ProfileGenerationSuccessorCommitError) -> Result<Response> {
    let (status, class) = match error.class() {
        ProfileGenerationSuccessorCommitErrorClass::StaleAuthority => (
            409,
            ProfileGenerationSuccessorInternalErrorClass::StaleAuthority,
        ),
        ProfileGenerationSuccessorCommitErrorClass::VersionConflict => (
            409,
            ProfileGenerationSuccessorInternalErrorClass::VersionConflict,
        ),
        ProfileGenerationSuccessorCommitErrorClass::IntegrityFailure => (
            500,
            ProfileGenerationSuccessorInternalErrorClass::IntegrityFailure,
        ),
        ProfileGenerationSuccessorCommitErrorClass::DependencyUnavailable => (
            503,
            ProfileGenerationSuccessorInternalErrorClass::DependencyUnavailable,
        ),
    };
    Response::from_json(&ProfileGenerationSuccessorInternalErrorResponse { class })
        .map(|response| response.with_status(status))
}

#[derive(Serialize)]
struct CoordinatorErrorResponse {
    code: &'static str,
}

fn device_adapter_integrity(_error: CoordinatorAdapterError) -> DeviceGenerationCommitError {
    device_integrity_failure()
}

fn profile_successor_adapter_integrity(
    _error: CoordinatorAdapterError,
) -> ProfileGenerationSuccessorCommitError {
    profile_successor_integrity()
}

fn device_stale_authority() -> DeviceGenerationCommitError {
    DeviceGenerationCommitError::new(DeviceGenerationCommitErrorClass::StaleAuthority)
}

fn device_version_conflict() -> DeviceGenerationCommitError {
    DeviceGenerationCommitError::new(DeviceGenerationCommitErrorClass::VersionConflict)
}

fn device_integrity_failure() -> DeviceGenerationCommitError {
    DeviceGenerationCommitError::new(DeviceGenerationCommitErrorClass::IntegrityFailure)
}

fn profile_successor_stale_authority() -> ProfileGenerationSuccessorCommitError {
    ProfileGenerationSuccessorCommitError::new(
        ProfileGenerationSuccessorCommitErrorClass::StaleAuthority,
    )
}

fn profile_successor_version_conflict() -> ProfileGenerationSuccessorCommitError {
    ProfileGenerationSuccessorCommitError::new(
        ProfileGenerationSuccessorCommitErrorClass::VersionConflict,
    )
}

fn profile_successor_integrity() -> ProfileGenerationSuccessorCommitError {
    ProfileGenerationSuccessorCommitError::new(
        ProfileGenerationSuccessorCommitErrorClass::IntegrityFailure,
    )
}

fn identifier_error(error: profile_platform_primitives::ParseOpaqueIdError) -> Error {
    Error::RustError(error.to_string())
}

fn adapter_error(error: CoordinatorAdapterError) -> Error {
    Error::RustError(error.to_string())
}

fn domain_error(error: session_domain::coordinator::CoordinatorError) -> Error {
    Error::RustError(error.to_string())
}

#[cfg(test)]
mod initial_commit_renewal_tests {
    use super::*;
    use application_ports::profile_generation_successor::ProfileGenerationWriterAuthorityRequest;
    use control_plane_contract::generation_initialization_api::{
        InitialGenerationRequest, InitialGenerationWriter,
    };
    use profile_platform_primitives::{ActorContext, CorrelationId, TenantScope};

    #[test]
    fn only_the_live_reserved_initial_writer_can_renew()
    -> core::result::Result<(), Box<dyn std::error::Error>> {
        let tenant = TenantId::parse("tenant_initial_gate_test")?;
        let profile = ProfileId::parse("profile_initial_gate_test")?;
        let actor_id = ActorId::parse("actor_initial_gate_test")?;
        let device = DeviceId::parse("device_initial_gate_test")?;
        let session = SessionId::parse("session_initial_gate_test")?;
        let fence = FencingToken::parse("fence_initial_gate_test")?;
        let mut document =
            StoredCoordinatorDocument::new(&tenant, &profile, CoordinatorConfig::new(30, 100, 20)?);
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_initial_gate_issue",
            1,
            1,
            StoredCoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: "intent_initial_gate_test".to_owned(),
                actor_id: actor_id.as_str().to_owned(),
                device_id: device.as_str().to_owned(),
                now_ms: 10,
                expires_at_ms: 20,
            },
        ))?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_initial_gate_claim",
            2,
            2,
            StoredCoordinatorCommand::Claim {
                launch_intent_id: "intent_initial_gate_test".to_owned(),
                actor_id: actor_id.as_str().to_owned(),
                device_id: device.as_str().to_owned(),
                session_id: session.as_str().to_owned(),
                fencing_token: fence.as_str().to_owned(),
                now_ms: 11,
            },
        ))?;
        let actor = ActorContext::new(
            TenantScope::new(tenant),
            actor_id,
            CorrelationId::parse("corr_initial_gate_test")?,
        );
        let authority = ProfileGenerationWriterAuthorityRequest::new(
            device,
            profile,
            session.clone(),
            fence.clone(),
            1,
        );
        let command = InitialGenerationRequest::Commit {
            generation_id: "generation_initial_gate_test".to_owned(),
            expected_profile_version: 1,
            writer: InitialGenerationWriter {
                session_id: session.as_str().to_owned(),
                epoch: 1,
                fencing_token: fence.as_str().to_owned(),
            },
            metadata_digest: "a".repeat(64),
            container_digest: "b".repeat(64),
            container_bytes: 4096,
        };
        let mut gate = StoredGenerationCommitGate::new(
            "digest".to_owned(),
            command.generation_id(),
            UnixMillis::new(12),
        );
        let renewal = CoordinatorCommand::RenewLease {
            session_id: session.clone(),
            epoch: 1,
            fencing_token: fence.clone(),
            now: UnixMillis::new(13),
            native_activity: None,
        };
        let coordinator = document.replay()?;
        assert!(!gate.allows_initial_renewal(&coordinator, &renewal));
        gate.initial_commit = Some(InitialCommitInternalRequest::from_domain(
            &actor, &authority, command,
        ));
        assert!(gate.allows_initial_renewal(&coordinator, &renewal));
        assert!(!gate.allows_initial_renewal(
            &coordinator,
            &CoordinatorCommand::RenewLease {
                session_id: session.clone(),
                epoch: 2,
                fencing_token: fence.clone(),
                now: UnixMillis::new(13),
                native_activity: None,
            },
        ));
        assert!(!gate.allows_initial_renewal(
            &coordinator,
            &CoordinatorCommand::RenewLease {
                session_id: session,
                epoch: 1,
                fencing_token: fence,
                now: UnixMillis::new(41),
                native_activity: None,
            },
        ));
        assert!(!gate.allows_initial_renewal(
            &coordinator,
            &CoordinatorCommand::Tick {
                now: UnixMillis::new(41),
            },
        ));
        Ok(())
    }
}

#[cfg(test)]
mod snapshot_wire_tests {
    use super::{CoordinatorObjectResponse, CoordinatorProjection};
    use control_plane_contract::coordinator_api::{
        CoordinatorOutcomeDto, CoordinatorResponseDto, CoordinatorStatusDto,
    };

    #[test]
    fn snapshot_wire_exposes_epoch_without_fencing_authority()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        for (status, epoch, expected) in [
            ("active", Some(45), CoordinatorStatusDto::Active),
            ("draining", Some(45), CoordinatorStatusDto::Draining),
            ("idle", None, CoordinatorStatusDto::Idle),
            ("uncertain", None, CoordinatorStatusDto::Uncertain),
        ] {
            let response = CoordinatorObjectResponse::from_snapshot(CoordinatorProjection {
                tenant_id: "tenant_snapshot_wire".to_owned(),
                profile_id: "profile_snapshot_wire".to_owned(),
                status: status.to_owned(),
                version: 787,
                sequence: 786,
                next_epoch: 46,
                active_session_id: epoch.map(|_| "session_snapshot_wire".to_owned()),
                active_device_id: epoch.map(|_| "device_snapshot_wire".to_owned()),
                active_epoch: epoch,
                idle_expires_at_ms: epoch.map(|_| 30_000),
                hard_expires_at_ms: epoch.map(|_| 900_000),
                drain_deadline_ms: (status == "draining").then_some(20_000),
                pending_launch_intent_id: None,
                pending_intent_expires_at_ms: None,
                native_activity: None,
            });
            let wire = serde_json::to_vec(&response)?;
            let bridge: CoordinatorResponseDto = serde_json::from_slice(&wire)?;
            assert_eq!(bridge.outcome, CoordinatorOutcomeDto::Snapshot);
            assert!(bridge.replayed);
            assert_eq!(bridge.projection.status, expected);
            assert_eq!(bridge.epoch, epoch);
            assert_eq!(bridge.epoch, bridge.projection.active_epoch);
            assert!(bridge.fencing_token.is_none());
        }
        Ok(())
    }
}
