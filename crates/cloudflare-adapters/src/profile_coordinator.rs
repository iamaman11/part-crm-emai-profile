use control_plane_contract::coordinator_api::CoordinatorNativeActivityDto;
use profile_platform_primitives::{
    ActorId, AggregateVersion, DeviceId, FencingToken, IdempotencyKey, LaunchIntentId, ProfileId,
    SessionId, TenantId, UnixMillis,
};
use serde::{Deserialize, Serialize};
use session_domain::coordinator::{
    CoordinatorCheckpoint, CoordinatorCommand, CoordinatorCommandEnvelope, CoordinatorConfig,
    CoordinatorDecision, CoordinatorError, CoordinatorLease, CoordinatorOutcome, CoordinatorStatus,
    NativeProfileActivity, PendingLaunchIntent, ProfileCoordinatorState, ReleaseDisposition,
};
use std::fmt;

// Keep the same recent-command idempotency window as the domain (32).
// Compact at 64 instead of letting healthy sessions exhaust a 4096-entry
// journal after hours of regular renewals. No separate owner or storage key.
const COMPACT_JOURNAL_AT: usize = 64;
const RETAIN_RECENT_COMMANDS: usize = 32;

#[must_use]
pub const fn native_activity_to_wire(value: NativeProfileActivity) -> CoordinatorNativeActivityDto {
    match value {
        NativeProfileActivity::Opening => CoordinatorNativeActivityDto::Opening,
        NativeProfileActivity::BrowserOpen => CoordinatorNativeActivityDto::BrowserOpen,
        NativeProfileActivity::Saving => CoordinatorNativeActivityDto::Saving,
        NativeProfileActivity::Reopening => CoordinatorNativeActivityDto::Reopening,
        NativeProfileActivity::BrowserOpenDuringSave => {
            CoordinatorNativeActivityDto::BrowserOpenDuringSave
        }
    }
}

#[must_use]
pub const fn native_activity_from_wire(
    value: CoordinatorNativeActivityDto,
) -> NativeProfileActivity {
    match value {
        CoordinatorNativeActivityDto::Opening => NativeProfileActivity::Opening,
        CoordinatorNativeActivityDto::BrowserOpen => NativeProfileActivity::BrowserOpen,
        CoordinatorNativeActivityDto::Saving => NativeProfileActivity::Saving,
        CoordinatorNativeActivityDto::Reopening => NativeProfileActivity::Reopening,
        CoordinatorNativeActivityDto::BrowserOpenDuringSave => {
            NativeProfileActivity::BrowserOpenDuringSave
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum StoredCoordinatorStatus {
    Idle,
    Active,
    Draining,
    Dirty,
    Uncertain,
}

impl From<CoordinatorStatus> for StoredCoordinatorStatus {
    fn from(value: CoordinatorStatus) -> Self {
        match value {
            CoordinatorStatus::Idle => Self::Idle,
            CoordinatorStatus::Active => Self::Active,
            CoordinatorStatus::Draining => Self::Draining,
            CoordinatorStatus::Dirty => Self::Dirty,
            CoordinatorStatus::Uncertain => Self::Uncertain,
        }
    }
}

impl From<StoredCoordinatorStatus> for CoordinatorStatus {
    fn from(value: StoredCoordinatorStatus) -> Self {
        match value {
            StoredCoordinatorStatus::Idle => Self::Idle,
            StoredCoordinatorStatus::Active => Self::Active,
            StoredCoordinatorStatus::Draining => Self::Draining,
            StoredCoordinatorStatus::Dirty => Self::Dirty,
            StoredCoordinatorStatus::Uncertain => Self::Uncertain,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct StoredPendingIntent {
    launch_intent_id: String,
    actor_id: String,
    device_id: String,
    expires_at_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct StoredActiveLease {
    session_id: String,
    device_id: String,
    epoch: u64,
    fencing_token: String,
    claimed_at_ms: u64,
    last_heartbeat_at_ms: u64,
    idle_expires_at_ms: u64,
    hard_expires_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_activity: Option<CoordinatorNativeActivityDto>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct StoredClaimIdentity {
    actor_id: String,
    device_id: String,
    session_id: String,
}

/// Same Durable Object document, bounded replay anchor. Existing documents
/// without a checkpoint are read unchanged; the first compaction is atomic
/// with the already-existing DO put of the command result.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct StoredCoordinatorCheckpoint {
    version: u64,
    sequence: u64,
    observed_at_ms: u64,
    next_epoch: u64,
    status: StoredCoordinatorStatus,
    pending_intent: Option<StoredPendingIntent>,
    #[serde(default)]
    recovery_claim_pending: bool,
    active_lease: Option<StoredActiveLease>,
    drain_deadline_ms: Option<u64>,
    last_claim: Option<StoredClaimIdentity>,
}

impl StoredCoordinatorCheckpoint {
    fn from_state(
        state: &ProfileCoordinatorState,
        last_claim: Option<StoredClaimIdentity>,
    ) -> Self {
        let value = state.checkpoint();
        let pending_intent = value.pending_intent.map(|p| StoredPendingIntent {
            launch_intent_id: p.launch_intent_id().as_str().to_owned(),
            actor_id: p.actor_id().as_str().to_owned(),
            device_id: p.device_id().as_str().to_owned(),
            expires_at_ms: p.expires_at().value(),
        });
        let active_lease = value.active_lease.map(|l| StoredActiveLease {
            session_id: l.session_id().as_str().to_owned(),
            device_id: l.device_id().as_str().to_owned(),
            epoch: l.epoch(),
            fencing_token: l.fencing_token().as_str().to_owned(),
            claimed_at_ms: l.claimed_at().value(),
            last_heartbeat_at_ms: l.last_heartbeat_at().value(),
            idle_expires_at_ms: l.idle_expires_at().value(),
            hard_expires_at_ms: l.hard_expires_at().value(),
            native_activity: l.native_activity().map(native_activity_to_wire),
        });
        Self {
            version: value.version.value(),
            sequence: value.sequence,
            observed_at_ms: value.observed_at.value(),
            next_epoch: value.next_epoch,
            status: value.status.into(),
            pending_intent,
            recovery_claim_pending: value.recovery_claim_pending,
            active_lease,
            drain_deadline_ms: value.drain_deadline.map(UnixMillis::value),
            // Preserve the original actor/device even after a crash or
            // uncertain release: that identity is the recovery admission gate.
            // active_claim_matches still requires a currently active lease.
            last_claim,
        }
    }

    fn into_domain(self) -> Result<CoordinatorCheckpoint, CoordinatorAdapterError> {
        let pending_intent = self
            .pending_intent
            .map(|p| {
                Ok::<_, CoordinatorAdapterError>(PendingLaunchIntent::restored(
                    LaunchIntentId::parse(p.launch_intent_id)?,
                    ActorId::parse(p.actor_id)?,
                    DeviceId::parse(p.device_id)?,
                    UnixMillis::new(p.expires_at_ms),
                ))
            })
            .transpose()?;
        let active_lease = self
            .active_lease
            .map(|l| {
                CoordinatorLease::restored(
                    SessionId::parse(l.session_id)?,
                    DeviceId::parse(l.device_id)?,
                    l.epoch,
                    FencingToken::parse(l.fencing_token)?,
                    UnixMillis::new(l.claimed_at_ms),
                    UnixMillis::new(l.last_heartbeat_at_ms),
                    UnixMillis::new(l.idle_expires_at_ms),
                    UnixMillis::new(l.hard_expires_at_ms),
                    l.native_activity.map(native_activity_from_wire),
                )
                .map_err(CoordinatorAdapterError::from)
            })
            .transpose()?;
        Ok(CoordinatorCheckpoint {
            version: AggregateVersion::new(self.version)?,
            sequence: self.sequence,
            observed_at: UnixMillis::new(self.observed_at_ms),
            next_epoch: self.next_epoch,
            status: self.status.into(),
            pending_intent,
            recovery_claim_pending: self.recovery_claim_pending,
            active_lease,
            drain_deadline: self.drain_deadline_ms.map(UnixMillis::new),
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StoredCoordinatorDocument {
    tenant_id: String,
    profile_id: String,
    idle_timeout_ms: u64,
    hard_timeout_ms: u64,
    drain_timeout_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkpoint: Option<StoredCoordinatorCheckpoint>,
    journal: Vec<StoredCoordinatorEnvelope>,
}

impl StoredCoordinatorDocument {
    pub fn new(tenant_id: &TenantId, profile_id: &ProfileId, config: CoordinatorConfig) -> Self {
        Self {
            tenant_id: tenant_id.as_str().to_owned(),
            profile_id: profile_id.as_str().to_owned(),
            idle_timeout_ms: config.idle_timeout_ms(),
            hard_timeout_ms: config.hard_timeout_ms(),
            drain_timeout_ms: config.drain_timeout_ms(),
            checkpoint: None,
            journal: Vec::new(),
        }
    }

    pub fn ensure_identity(
        &self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
    ) -> Result<(), CoordinatorAdapterError> {
        if self.tenant_id != tenant_id.as_str() {
            return Err(CoordinatorAdapterError::TenantMismatch);
        }
        if self.profile_id != profile_id.as_str() {
            return Err(CoordinatorAdapterError::ProfileMismatch);
        }
        Ok(())
    }

    pub fn apply(
        &mut self,
        mut envelope: StoredCoordinatorEnvelope,
    ) -> Result<CoordinatorApplied, CoordinatorAdapterError> {
        // The authenticated HTTP ingress supplies a new server timestamp on
        // each request. Recover the exact timestamp of a known lease command
        // before domain replay; every client-controlled field must still match.
        if let Some(original) = self
            .journal
            .iter()
            .find(|original| original.idempotency_key == envelope.idempotency_key)
            && envelope.command.reuse_lease_command_time(&original.command)
            && envelope != *original
        {
            return Err(CoordinatorAdapterError::Domain(
                CoordinatorError::IdempotencyConflict,
            ));
        }
        let mut state = self.replay()?;
        if let StoredCoordinatorCommand::IssueLaunchIntent {
            actor_id,
            device_id,
            ..
        } = &envelope.command
        {
            // An expired recovery intent remains a reservation for the
            // original device even when its D1 projection is Idle. Never
            // admit a foreign plain IssueLaunchIntent in that gap.
            if state.recovery_claim_pending()
                && !self.last_claim_matches(
                    &ActorId::parse(actor_id.clone())?,
                    &DeviceId::parse(device_id.clone())?,
                )
            {
                return Err(CoordinatorAdapterError::Domain(
                    CoordinatorError::StaleWriter,
                ));
            }
        }
        if let StoredCoordinatorCommand::RecoverAndIssueLaunchIntent {
            actor_id,
            device_id,
            ..
        } = &envelope.command
        {
            if !self.last_claim_matches(
                &ActorId::parse(actor_id.clone())?,
                &DeviceId::parse(device_id.clone())?,
            ) {
                return Err(CoordinatorAdapterError::Domain(
                    CoordinatorError::StaleWriter,
                ));
            }
        }
        let previous_sequence = state.last_sequence();
        let decision = state.apply(envelope.to_domain()?)?;
        let appended = decision.sequence() > previous_sequence;
        if appended {
            self.journal.push(envelope);
            if self.journal.len() >= COMPACT_JOURNAL_AT {
                self.compact_journal()?;
            }
        }
        Ok(CoordinatorApplied {
            projection: CoordinatorProjection::from_state(&state),
            decision,
            appended,
            next_alarm_at: next_alarm_at(&state),
        })
    }

    fn restore_base(&self) -> Result<ProfileCoordinatorState, CoordinatorAdapterError> {
        let tenant = TenantId::parse(self.tenant_id.clone())?;
        let profile = ProfileId::parse(self.profile_id.clone())?;
        let config = CoordinatorConfig::new(
            self.idle_timeout_ms,
            self.hard_timeout_ms,
            self.drain_timeout_ms,
        )?;
        match self.checkpoint.clone() {
            Some(stored) => ProfileCoordinatorState::restore_checkpoint(
                tenant,
                profile,
                config,
                stored.into_domain()?,
            )
            .map_err(CoordinatorAdapterError::from),
            None => Ok(ProfileCoordinatorState::new(tenant, profile, config)),
        }
    }

    pub fn replay(&self) -> Result<ProfileCoordinatorState, CoordinatorAdapterError> {
        let mut state = self.restore_base()?;
        for envelope in &self.journal {
            state.apply(envelope.to_domain()?)?;
        }
        Ok(state)
    }

    fn compact_journal(&mut self) -> Result<(), CoordinatorAdapterError> {
        let count = self.journal.len().saturating_sub(RETAIN_RECENT_COMMANDS);
        if count == 0 {
            return Ok(());
        }
        let mut anchor = self.restore_base()?;
        let mut last_claim = self.checkpoint.as_ref().and_then(|p| p.last_claim.clone());
        for envelope in self.journal.iter().take(count) {
            anchor.apply(envelope.to_domain()?)?;
            if let StoredCoordinatorCommand::Claim {
                actor_id,
                device_id,
                session_id,
                ..
            } = &envelope.command
            {
                last_claim = Some(StoredClaimIdentity {
                    actor_id: actor_id.clone(),
                    device_id: device_id.clone(),
                    session_id: session_id.clone(),
                });
            }
        }
        let next = StoredCoordinatorCheckpoint::from_state(&anchor, last_claim);
        // Verify full replay equality BEFORE changing the stored journal.
        let expected = self.replay()?.checkpoint();
        let mut verified = ProfileCoordinatorState::restore_checkpoint(
            anchor.tenant_id().clone(),
            anchor.profile_id().clone(),
            anchor.config(),
            next.clone().into_domain()?,
        )?;
        for envelope in self.journal.iter().skip(count) {
            verified.apply(envelope.to_domain()?)?;
        }
        if verified.checkpoint() != expected {
            return Err(CoordinatorAdapterError::Domain(
                CoordinatorError::InvalidCheckpoint,
            ));
        }
        self.checkpoint = Some(next);
        self.journal.drain(..count);
        Ok(())
    }

    pub fn projection(&self) -> Result<CoordinatorProjection, CoordinatorAdapterError> {
        let state = self.replay()?;
        let mut projection = CoordinatorProjection::from_state(&state);
        // An expired recovery intent leaves a durable original-device
        // reservation even though the internal aggregate is Idle. The live
        // read projection must not describe it as available to other devices.
        // Do not change historical applied-command receipts or journal replay.
        if state.recovery_claim_pending() && state.pending_intent().is_none() {
            projection.status = status_name(CoordinatorStatus::Uncertain).to_owned();
        }
        Ok(projection)
    }

    /// The last original Claim must belong to the exact CNG-authenticated
    /// actor and device; recent journal and checkpoint share this one owner.
    #[must_use]
    pub fn last_claim_matches(&self, actor: &ActorId, device: &DeviceId) -> bool {
        for envelope in self.journal.iter().rev() {
            if let StoredCoordinatorCommand::Claim {
                actor_id,
                device_id,
                ..
            } = &envelope.command
            {
                return actor_id == actor.as_str() && device_id == device.as_str();
            }
        }
        self.checkpoint
            .as_ref()
            .and_then(|cp| cp.last_claim.as_ref())
            .is_some_and(|last| {
                last.actor_id == actor.as_str() && last.device_id == device.as_str()
            })
    }

    /// Prove that the current live coordinator lease was created by the exact P2 Claim actor,
    /// device and session. The journal is the authoritative provenance source; no duplicate D1
    /// session-binding table is introduced for P3.
    pub fn active_claim_matches(
        &self,
        actor_id: &ActorId,
        device_id: &DeviceId,
        session_id: &SessionId,
    ) -> Result<bool, CoordinatorAdapterError> {
        let state = self.replay()?;
        let Some(active) = state.active_lease() else {
            return Ok(false);
        };
        if active.device_id() != device_id || active.session_id() != session_id {
            return Ok(false);
        }

        Ok(self.last_claim_session_matches(actor_id, device_id, session_id))
    }

    /// The original claim must still be the last one, even when its Release
    /// already committed. A foreign or later session cannot replay it.
    #[must_use]
    pub fn last_claim_session_matches(
        &self,
        actor_id: &ActorId,
        device_id: &DeviceId,
        session_id: &SessionId,
    ) -> bool {
        for envelope in self.journal.iter().rev() {
            if let StoredCoordinatorCommand::Claim {
                actor_id: stored_actor,
                device_id: stored_device,
                session_id: stored_session,
                ..
            } = &envelope.command
            {
                return stored_actor == actor_id.as_str()
                    && stored_device == device_id.as_str()
                    && stored_session == session_id.as_str();
            }
        }
        self.checkpoint
            .as_ref()
            .and_then(|cp| cp.last_claim.as_ref())
            .is_some_and(|last| {
                last.actor_id == actor_id.as_str()
                    && last.device_id == device_id.as_str()
                    && last.session_id == session_id.as_str()
            })
    }

    #[must_use]
    pub fn journal_len(&self) -> usize {
        self.journal.len()
    }

    #[must_use]
    pub fn is_journal_empty(&self) -> bool {
        self.journal.is_empty()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StoredCoordinatorEnvelope {
    idempotency_key: String,
    sequence: u64,
    expected_version: u64,
    command: StoredCoordinatorCommand,
}

impl StoredCoordinatorEnvelope {
    #[must_use]
    pub fn new(
        idempotency_key: impl Into<String>,
        sequence: u64,
        expected_version: u64,
        command: StoredCoordinatorCommand,
    ) -> Self {
        Self {
            idempotency_key: idempotency_key.into(),
            sequence,
            expected_version,
            command,
        }
    }

    pub fn to_domain(&self) -> Result<CoordinatorCommandEnvelope, CoordinatorAdapterError> {
        Ok(CoordinatorCommandEnvelope::new(
            IdempotencyKey::parse(self.idempotency_key.clone())?,
            self.sequence,
            AggregateVersion::new(self.expected_version)?,
            self.command.to_domain()?,
        )?)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredReleaseDisposition {
    Clean,
    Dirty,
    Uncertain,
}

impl From<StoredReleaseDisposition> for ReleaseDisposition {
    fn from(value: StoredReleaseDisposition) -> Self {
        match value {
            StoredReleaseDisposition::Clean => Self::Clean,
            StoredReleaseDisposition::Dirty => Self::Dirty,
            StoredReleaseDisposition::Uncertain => Self::Uncertain,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StoredCoordinatorCommand {
    IssueLaunchIntent {
        launch_intent_id: String,
        actor_id: String,
        device_id: String,
        now_ms: u64,
        expires_at_ms: u64,
    },
    RecoverAndIssueLaunchIntent {
        launch_intent_id: String,
        actor_id: String,
        device_id: String,
        now_ms: u64,
        expires_at_ms: u64,
    },
    Claim {
        launch_intent_id: String,
        actor_id: String,
        device_id: String,
        session_id: String,
        fencing_token: String,
        now_ms: u64,
    },
    Heartbeat {
        session_id: String,
        epoch: u64,
        fencing_token: String,
        now_ms: u64,
    },
    /// New event type. Historical heartbeat events replay as before.
    RenewLease {
        session_id: String,
        epoch: u64,
        fencing_token: String,
        now_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native_activity: Option<CoordinatorNativeActivityDto>,
    },
    Release {
        session_id: String,
        epoch: u64,
        fencing_token: String,
        disposition: StoredReleaseDisposition,
        now_ms: u64,
    },
    BeginDrain {
        now_ms: u64,
    },
    Tick {
        now_ms: u64,
    },
    MarkRecovered {
        now_ms: u64,
    },
}

impl StoredCoordinatorCommand {
    /// Only lease commands have a server-generated time and no other
    /// generated value. The original command remains the sole replay input.
    fn reuse_lease_command_time(&mut self, original: &Self) -> bool {
        match (self, original) {
            (Self::Heartbeat { now_ms, .. }, Self::Heartbeat { now_ms: old, .. })
            | (Self::RenewLease { now_ms, .. }, Self::RenewLease { now_ms: old, .. })
            | (Self::Release { now_ms, .. }, Self::Release { now_ms: old, .. }) => {
                *now_ms = *old;
                true
            }
            _ => false,
        }
    }

    fn to_domain(&self) -> Result<CoordinatorCommand, CoordinatorAdapterError> {
        Ok(match self {
            Self::IssueLaunchIntent {
                launch_intent_id,
                actor_id,
                device_id,
                now_ms,
                expires_at_ms,
            } => CoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: LaunchIntentId::parse(launch_intent_id.clone())?,
                actor_id: ActorId::parse(actor_id.clone())?,
                device_id: DeviceId::parse(device_id.clone())?,
                now: UnixMillis::new(*now_ms),
                expires_at: UnixMillis::new(*expires_at_ms),
            },
            Self::RecoverAndIssueLaunchIntent {
                launch_intent_id,
                actor_id,
                device_id,
                now_ms,
                expires_at_ms,
            } => CoordinatorCommand::RecoverAndIssueLaunchIntent {
                launch_intent_id: LaunchIntentId::parse(launch_intent_id.clone())?,
                actor_id: ActorId::parse(actor_id.clone())?,
                device_id: DeviceId::parse(device_id.clone())?,
                now: UnixMillis::new(*now_ms),
                expires_at: UnixMillis::new(*expires_at_ms),
            },
            Self::Claim {
                launch_intent_id,
                actor_id,
                device_id,
                session_id,
                fencing_token,
                now_ms,
            } => CoordinatorCommand::Claim {
                launch_intent_id: LaunchIntentId::parse(launch_intent_id.clone())?,
                actor_id: ActorId::parse(actor_id.clone())?,
                device_id: DeviceId::parse(device_id.clone())?,
                session_id: SessionId::parse(session_id.clone())?,
                fencing_token: FencingToken::parse(fencing_token.clone())?,
                now: UnixMillis::new(*now_ms),
            },
            Self::Heartbeat {
                session_id,
                epoch,
                fencing_token,
                now_ms,
            } => CoordinatorCommand::Heartbeat {
                session_id: SessionId::parse(session_id.clone())?,
                epoch: *epoch,
                fencing_token: FencingToken::parse(fencing_token.clone())?,
                now: UnixMillis::new(*now_ms),
            },
            Self::RenewLease {
                session_id,
                epoch,
                fencing_token,
                now_ms,
                native_activity,
            } => CoordinatorCommand::RenewLease {
                session_id: SessionId::parse(session_id.clone())?,
                epoch: *epoch,
                fencing_token: FencingToken::parse(fencing_token.clone())?,
                now: UnixMillis::new(*now_ms),
                native_activity: native_activity.map(native_activity_from_wire),
            },
            Self::Release {
                session_id,
                epoch,
                fencing_token,
                disposition,
                now_ms,
            } => CoordinatorCommand::Release {
                session_id: SessionId::parse(session_id.clone())?,
                epoch: *epoch,
                fencing_token: FencingToken::parse(fencing_token.clone())?,
                disposition: (*disposition).into(),
                now: UnixMillis::new(*now_ms),
            },
            Self::BeginDrain { now_ms } => CoordinatorCommand::BeginDrain {
                now: UnixMillis::new(*now_ms),
            },
            Self::Tick { now_ms } => CoordinatorCommand::Tick {
                now: UnixMillis::new(*now_ms),
            },
            Self::MarkRecovered { now_ms } => CoordinatorCommand::MarkRecovered {
                now: UnixMillis::new(*now_ms),
            },
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoordinatorApplied {
    projection: CoordinatorProjection,
    decision: CoordinatorDecision,
    appended: bool,
    next_alarm_at: Option<UnixMillis>,
}

impl CoordinatorApplied {
    #[must_use]
    pub const fn projection(&self) -> &CoordinatorProjection {
        &self.projection
    }

    #[must_use]
    pub const fn decision(&self) -> &CoordinatorDecision {
        &self.decision
    }

    #[must_use]
    pub const fn appended(&self) -> bool {
        self.appended
    }

    #[must_use]
    pub const fn next_alarm_at(&self) -> Option<UnixMillis> {
        self.next_alarm_at
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CoordinatorProjection {
    pub tenant_id: String,
    pub profile_id: String,
    pub status: String,
    pub version: u64,
    pub sequence: u64,
    pub next_epoch: u64,
    pub active_session_id: Option<String>,
    pub active_device_id: Option<String>,
    pub active_epoch: Option<u64>,
    pub idle_expires_at_ms: Option<u64>,
    pub hard_expires_at_ms: Option<u64>,
    pub drain_deadline_ms: Option<u64>,
    pub pending_launch_intent_id: Option<String>,
    pub pending_intent_expires_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_activity: Option<CoordinatorNativeActivityDto>,
}

impl CoordinatorProjection {
    fn from_state(state: &ProfileCoordinatorState) -> Self {
        let lease = state.active_lease();
        let intent = state.pending_intent();
        Self {
            tenant_id: state.tenant_id().as_str().to_owned(),
            profile_id: state.profile_id().as_str().to_owned(),
            status: status_name(state.status()).to_owned(),
            version: state.version().value(),
            sequence: state.last_sequence(),
            next_epoch: state.next_epoch(),
            active_session_id: lease.map(|value| value.session_id().as_str().to_owned()),
            active_device_id: lease.map(|value| value.device_id().as_str().to_owned()),
            active_epoch: lease.map(session_domain::coordinator::CoordinatorLease::epoch),
            idle_expires_at_ms: lease.map(|value| value.idle_expires_at().value()),
            hard_expires_at_ms: lease.map(|value| value.hard_expires_at().value()),
            drain_deadline_ms: state.drain_deadline().map(UnixMillis::value),
            pending_launch_intent_id: intent
                .map(|value| value.launch_intent_id().as_str().to_owned()),
            pending_intent_expires_at_ms: intent.map(|value| value.expires_at().value()),
            native_activity: lease
                .and_then(CoordinatorLease::native_activity)
                .map(native_activity_to_wire),
        }
    }
}

#[must_use]
pub fn outcome_name(outcome: &CoordinatorOutcome) -> &'static str {
    match outcome {
        CoordinatorOutcome::LaunchIntentIssued { .. } => "launch_intent_issued",
        CoordinatorOutcome::LeaseClaimed { .. } => "lease_claimed",
        CoordinatorOutcome::HeartbeatAccepted { .. } => "heartbeat_accepted",
        CoordinatorOutcome::Released { .. } => "released",
        CoordinatorOutcome::DrainStarted { .. } => "drain_started",
        CoordinatorOutcome::TimedOut { .. } => "timed_out",
        CoordinatorOutcome::LaunchIntentExpired => "launch_intent_expired",
        CoordinatorOutcome::Recovered => "recovered",
        CoordinatorOutcome::NoChange => "no_change",
    }
}

fn status_name(status: CoordinatorStatus) -> &'static str {
    match status {
        CoordinatorStatus::Idle => "idle",
        CoordinatorStatus::Active => "active",
        CoordinatorStatus::Draining => "draining",
        CoordinatorStatus::Dirty => "dirty",
        CoordinatorStatus::Uncertain => "uncertain",
    }
}

fn next_alarm_at(state: &ProfileCoordinatorState) -> Option<UnixMillis> {
    let intent_deadline = state.pending_intent().map(|intent| intent.expires_at());
    let lease_deadline = state.active_lease().map(|lease| {
        let mut deadline = lease.idle_expires_at();
        if lease.hard_expires_at() < deadline {
            deadline = lease.hard_expires_at();
        }
        if let Some(drain_deadline) = state.drain_deadline()
            && drain_deadline < deadline
        {
            deadline = drain_deadline;
        }
        deadline
    });
    match (intent_deadline, lease_deadline) {
        (Some(left), Some(right)) => Some(if left < right { left } else { right }),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum CoordinatorAdapterError {
    Identifier(profile_platform_primitives::ParseOpaqueIdError),
    ZeroVersion(profile_platform_primitives::ZeroAggregateVersion),
    Domain(CoordinatorError),
    TenantMismatch,
    ProfileMismatch,
    JournalCapacityExceeded,
}

impl fmt::Display for CoordinatorAdapterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identifier(error) => error.fmt(formatter),
            Self::ZeroVersion(error) => error.fmt(formatter),
            Self::Domain(error) => error.fmt(formatter),
            Self::TenantMismatch => formatter.write_str("coordinator tenant mismatch"),
            Self::ProfileMismatch => formatter.write_str("coordinator profile mismatch"),
            Self::JournalCapacityExceeded => {
                formatter.write_str("coordinator journal capacity exceeded")
            }
        }
    }
}

impl std::error::Error for CoordinatorAdapterError {}

impl From<profile_platform_primitives::ParseOpaqueIdError> for CoordinatorAdapterError {
    fn from(value: profile_platform_primitives::ParseOpaqueIdError) -> Self {
        Self::Identifier(value)
    }
}

impl From<profile_platform_primitives::ZeroAggregateVersion> for CoordinatorAdapterError {
    fn from(value: profile_platform_primitives::ZeroAggregateVersion) -> Self {
        Self::ZeroVersion(value)
    }
}

impl From<CoordinatorError> for CoordinatorAdapterError {
    fn from(value: CoordinatorError) -> Self {
        Self::Domain(value)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CoordinatorAdapterError, StoredCoordinatorCommand, StoredCoordinatorDocument,
        StoredCoordinatorEnvelope, StoredReleaseDisposition,
    };
    use profile_platform_primitives::{ActorId, DeviceId, ProfileId, SessionId, TenantId};
    use session_domain::coordinator::CoordinatorConfig;

    fn document() -> Result<StoredCoordinatorDocument, Box<dyn std::error::Error>> {
        Ok(StoredCoordinatorDocument::new(
            &TenantId::parse("tenant_01JADAPTER")?,
            &ProfileId::parse("profile_01JADAPTER")?,
            CoordinatorConfig::new(10, 100, 20)?,
        ))
    }

    #[test]
    fn journal_replays_and_preserves_idempotent_decision() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut document = document()?;
        let issue = StoredCoordinatorEnvelope::new(
            "idem_issue_01JADAPTER",
            1,
            1,
            StoredCoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: "intent_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                now_ms: 10,
                expires_at_ms: 50,
            },
        );
        let first = document.apply(issue.clone())?;
        let duplicate = document.apply(issue)?;
        assert!(first.appended());
        assert!(!duplicate.appended());
        assert_eq!(first.decision(), duplicate.decision());
        assert_eq!(document.journal_len(), 1);
        assert_eq!(document.projection()?.sequence, 1);
        Ok(())
    }

    #[test]
    fn active_claim_provenance_is_bound_to_exact_actor_device_and_session()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut document = document()?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_issue_01JADAPTER",
            1,
            1,
            StoredCoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: "intent_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                now_ms: 10,
                expires_at_ms: 50,
            },
        ))?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_claim_01JADAPTER",
            2,
            2,
            StoredCoordinatorCommand::Claim {
                launch_intent_id: "intent_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                session_id: "session_01JADAPTER".to_owned(),
                fencing_token: "fence_01JADAPTER".to_owned(),
                now_ms: 11,
            },
        ))?;

        let actor = ActorId::parse("actor_01JADAPTER")?;
        let device = DeviceId::parse("device_01JADAPTER")?;
        let session = SessionId::parse("session_01JADAPTER")?;
        assert!(document.active_claim_matches(&actor, &device, &session)?);
        assert!(!document.active_claim_matches(
            &ActorId::parse("actor_02JADAPTER")?,
            &device,
            &session,
        )?);
        assert!(!document.active_claim_matches(
            &actor,
            &device,
            &SessionId::parse("session_02JADAPTER")?,
        )?);
        Ok(())
    }

    #[test]
    fn release_and_renew_replay_reuse_server_time_but_not_changed_client_fields()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut document = document()?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_issue_replay_01",
            1,
            1,
            StoredCoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: "intent_replay_01".to_owned(),
                actor_id: "actor_replay_01".to_owned(),
                device_id: "device_replay_01".to_owned(),
                now_ms: 10,
                expires_at_ms: 50,
            },
        ))?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_claim_replay_01",
            2,
            2,
            StoredCoordinatorCommand::Claim {
                launch_intent_id: "intent_replay_01".to_owned(),
                actor_id: "actor_replay_01".to_owned(),
                device_id: "device_replay_01".to_owned(),
                session_id: "session_replay_01".to_owned(),
                fencing_token: "fence_replay_01".to_owned(),
                now_ms: 11,
            },
        ))?;
        let renew = |now_ms| {
            StoredCoordinatorEnvelope::new(
                "idem_renew_replay_01",
                3,
                3,
                StoredCoordinatorCommand::RenewLease {
                    session_id: "session_replay_01".to_owned(),
                    epoch: 1,
                    fencing_token: "fence_replay_01".to_owned(),
                    now_ms,
                    native_activity: Some(super::CoordinatorNativeActivityDto::Saving),
                },
            )
        };
        let first = document.apply(renew(12))?;
        let replay = document.apply(renew(16))?;
        assert!(!replay.appended());
        assert_eq!(first.decision(), replay.decision());

        let release = |now_ms, disposition| {
            StoredCoordinatorEnvelope::new(
                "idem_release_replay_01",
                4,
                4,
                StoredCoordinatorCommand::Release {
                    session_id: "session_replay_01".to_owned(),
                    epoch: 1,
                    fencing_token: "fence_replay_01".to_owned(),
                    disposition,
                    now_ms,
                },
            )
        };
        let first = document.apply(release(17, StoredReleaseDisposition::Clean))?;
        let actor = ActorId::parse("actor_replay_01")?;
        let device = DeviceId::parse("device_replay_01")?;
        let session = SessionId::parse("session_replay_01")?;
        assert!(!document.active_claim_matches(&actor, &device, &session)?);
        assert!(document.last_claim_session_matches(&actor, &device, &session));
        assert!(!document.last_claim_session_matches(
            &actor,
            &DeviceId::parse("device_foreign")?,
            &session,
        ));
        let replay = document.apply(release(90, StoredReleaseDisposition::Clean))?;
        assert!(!replay.appended());
        assert_eq!(first.decision(), replay.decision());
        assert!(matches!(
            document.apply(release(91, StoredReleaseDisposition::Uncertain)),
            Err(CoordinatorAdapterError::Domain(
                session_domain::coordinator::CoordinatorError::IdempotencyConflict
            ))
        ));
        assert_eq!(document.projection()?.sequence, 4);
        Ok(())
    }

    #[test]
    fn bounded_checkpoint_preserves_live_claim_and_replay_for_long_sessions()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut document = document()?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_issue_long_01JADAPTER",
            1,
            1,
            StoredCoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: "intent_long_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                now_ms: 1,
                expires_at_ms: 500,
            },
        ))?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_claim_long_01JADAPTER",
            2,
            2,
            StoredCoordinatorCommand::Claim {
                launch_intent_id: "intent_long_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                session_id: "session_long_01JADAPTER".to_owned(),
                fencing_token: "fence_long_01JADAPTER".to_owned(),
                now_ms: 2,
            },
        ))?;
        // Exceeds the previous 4096-event lifetime. Every renewal advances
        // the original coordinator fence and must not grow the DO journal.
        for sequence in 3_u64..=4_200 {
            document.apply(StoredCoordinatorEnvelope::new(
                format!("idem_roll_{sequence:08}_01JADAPTER"),
                sequence,
                sequence,
                StoredCoordinatorCommand::RenewLease {
                    session_id: "session_long_01JADAPTER".to_owned(),
                    epoch: 1,
                    fencing_token: "fence_long_01JADAPTER".to_owned(),
                    now_ms: sequence,
                    native_activity: Some(super::CoordinatorNativeActivityDto::Saving),
                },
            ))?;
            assert!(document.journal_len() < super::COMPACT_JOURNAL_AT);
        }
        assert_eq!(document.projection()?.sequence, 4_200);
        assert_eq!(
            document.projection()?.native_activity,
            Some(super::CoordinatorNativeActivityDto::Saving)
        );
        assert_eq!(
            document.replay()?.active_lease().map(|l| l.epoch()),
            Some(1)
        );
        assert!(document.active_claim_matches(
            &ActorId::parse("actor_01JADAPTER")?,
            &DeviceId::parse("device_01JADAPTER")?,
            &SessionId::parse("session_long_01JADAPTER")?,
        )?);
        assert!(!document.active_claim_matches(
            &ActorId::parse("actor_other_01JADAPTER")?,
            &DeviceId::parse("device_01JADAPTER")?,
            &SessionId::parse("session_long_01JADAPTER")?,
        )?);
        let encoded = serde_json::to_vec(&document)?;
        let restored: StoredCoordinatorDocument = serde_json::from_slice(&encoded)?;
        assert_eq!(
            restored.replay()?.checkpoint(),
            document.replay()?.checkpoint()
        );
        assert_eq!(restored.journal_len(), document.journal_len());
        Ok(())
    }

    #[test]
    fn uncertain_recovery_is_single_atomic_same_device_intent()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut document = document()?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_recovery_issue_01JADAPTER",
            1,
            1,
            StoredCoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: "intent_recovery_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                now_ms: 1,
                expires_at_ms: 50,
            },
        ))?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_recovery_claim_01JADAPTER",
            2,
            2,
            StoredCoordinatorCommand::Claim {
                launch_intent_id: "intent_recovery_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                session_id: "session_recovery_01JADAPTER".to_owned(),
                fencing_token: "fence_recovery_01JADAPTER".to_owned(),
                now_ms: 2,
            },
        ))?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_recovery_uncertain_01JADAPTER",
            3,
            3,
            StoredCoordinatorCommand::Release {
                session_id: "session_recovery_01JADAPTER".to_owned(),
                epoch: 1,
                fencing_token: "fence_recovery_01JADAPTER".to_owned(),
                disposition: StoredReleaseDisposition::Uncertain,
                now_ms: 3,
            },
        ))?;
        let wrong = StoredCoordinatorEnvelope::new(
            "idem_wrong_device_01JADAPTER",
            4,
            4,
            StoredCoordinatorCommand::RecoverAndIssueLaunchIntent {
                launch_intent_id: "intent_new_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_foreign_01JADAPTER".to_owned(),
                now_ms: 4,
                expires_at_ms: 54,
            },
        );
        assert!(document.apply(wrong).is_err());
        assert_eq!(document.replay()?.last_sequence(), 3);
        assert_eq!(
            document.replay()?.status(),
            session_domain::coordinator::CoordinatorStatus::Uncertain
        );
        let same = StoredCoordinatorEnvelope::new(
            "idem_same_device_01JADAPTER",
            4,
            4,
            StoredCoordinatorCommand::RecoverAndIssueLaunchIntent {
                launch_intent_id: "intent_new_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                now_ms: 4,
                expires_at_ms: 54,
            },
        );
        let first = document.apply(same.clone())?;
        let replayed = document.apply(same)?;
        assert_eq!(first.decision(), replayed.decision());
        assert!(!replayed.appended());
        assert_eq!(
            document.replay()?.status(),
            session_domain::coordinator::CoordinatorStatus::Idle
        );
        assert_eq!(document.projection()?.sequence, 4);
        assert_eq!(
            document
                .projection()?
                .pending_launch_intent_id
                .as_ref()
                .map(|v| v.as_str()),
            Some("intent_new_01JADAPTER")
        );
        // Only original actor/device can claim the one pending launch. The
        // old session and fence are gone; next Claim receives a fresh epoch.
        let claimed = document.apply(StoredCoordinatorEnvelope::new(
            "idem_recovery_claim_fresh_01JADAPTER",
            5,
            5,
            StoredCoordinatorCommand::Claim {
                launch_intent_id: "intent_new_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                session_id: "session_fresh_01JADAPTER".to_owned(),
                fencing_token: "fence_fresh_01JADAPTER".to_owned(),
                now_ms: 5,
            },
        ))?;
        assert!(matches!(
            claimed.decision().outcome(),
            session_domain::coordinator::CoordinatorOutcome::LeaseClaimed { lease } if lease.epoch() == 2
        ));
        Ok(())
    }

    #[test]
    fn uncertain_claim_provenance_survives_compaction() -> Result<(), Box<dyn std::error::Error>> {
        let mut document = document()?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_uncertain_issue_01JADAPTER",
            1,
            1,
            StoredCoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: "intent_uncertain_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                now_ms: 1,
                expires_at_ms: 50,
            },
        ))?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_uncertain_claim_01JADAPTER",
            2,
            2,
            StoredCoordinatorCommand::Claim {
                launch_intent_id: "intent_uncertain_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                session_id: "session_uncertain_01JADAPTER".to_owned(),
                fencing_token: "fence_uncertain_01JADAPTER".to_owned(),
                now_ms: 2,
            },
        ))?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_uncertain_release_01JADAPTER",
            3,
            3,
            StoredCoordinatorCommand::Release {
                session_id: "session_uncertain_01JADAPTER".to_owned(),
                epoch: 1,
                fencing_token: "fence_uncertain_01JADAPTER".to_owned(),
                disposition: StoredReleaseDisposition::Uncertain,
                now_ms: 3,
            },
        ))?;
        for n in 4_u64..=70 {
            document.apply(StoredCoordinatorEnvelope::new(
                format!("idem_uncertain_tick_{n:04}_01JADAPTER"),
                n,
                n,
                StoredCoordinatorCommand::Tick { now_ms: n },
            ))?;
        }
        assert!(document.journal_len() < super::COMPACT_JOURNAL_AT);
        let encoded = serde_json::to_vec(&document)?;
        let mut reloaded: StoredCoordinatorDocument = serde_json::from_slice(&encoded)?;
        assert!(reloaded.last_claim_matches(
            &ActorId::parse("actor_01JADAPTER")?,
            &DeviceId::parse("device_01JADAPTER")?,
        ));
        assert!(!reloaded.last_claim_matches(
            &ActorId::parse("actor_01JADAPTER")?,
            &DeviceId::parse("device_foreign_01JADAPTER")?,
        ));
        reloaded.apply(StoredCoordinatorEnvelope::new(
            "idem_uncertain_recover_after_compact_01JADAPTER",
            71,
            71,
            StoredCoordinatorCommand::RecoverAndIssueLaunchIntent {
                launch_intent_id: "intent_after_compact_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                now_ms: 71,
                expires_at_ms: 90,
            },
        ))?;
        assert_eq!(
            reloaded.replay()?.status(),
            session_domain::coordinator::CoordinatorStatus::Idle
        );
        assert!(reloaded.replay()?.recovery_claim_pending());

        // Crash before Claim: expiry never releases the profile to a foreign
        // device, even when the original Claim was checkpoint-compacted.
        reloaded.apply(StoredCoordinatorEnvelope::new(
            "idem_recovery_expire_01JADAPTER",
            72,
            72,
            StoredCoordinatorCommand::Tick { now_ms: 91 },
        ))?;
        assert!(reloaded.replay()?.pending_intent().is_none());
        assert!(reloaded.replay()?.recovery_claim_pending());
        assert_eq!(reloaded.projection()?.status, "uncertain");
        let foreign = StoredCoordinatorEnvelope::new(
            "idem_foreign_after_expiry_01JADAPTER",
            73,
            73,
            StoredCoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: "intent_foreign_after_expiry_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_foreign_01JADAPTER".to_owned(),
                now_ms: 92,
                expires_at_ms: 120,
            },
        );
        assert!(reloaded.apply(foreign).is_err());
        assert_eq!(reloaded.replay()?.last_sequence(), 72);
        reloaded.apply(StoredCoordinatorEnvelope::new(
            "idem_original_after_expiry_01JADAPTER",
            73,
            73,
            StoredCoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: "intent_original_after_expiry_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                now_ms: 92,
                expires_at_ms: 120,
            },
        ))?;
        assert!(reloaded.replay()?.recovery_claim_pending());
        reloaded.apply(StoredCoordinatorEnvelope::new(
            "idem_original_fresh_claim_01JADAPTER",
            74,
            74,
            StoredCoordinatorCommand::Claim {
                launch_intent_id: "intent_original_after_expiry_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                session_id: "session_after_expiry_01JADAPTER".to_owned(),
                fencing_token: "fence_after_expiry_01JADAPTER".to_owned(),
                now_ms: 93,
            },
        ))?;
        assert_eq!(
            reloaded.replay()?.status(),
            session_domain::coordinator::CoordinatorStatus::Active
        );
        assert!(!reloaded.replay()?.recovery_claim_pending());
        Ok(())
    }

    #[test]
    fn old_document_without_checkpoint_remains_readable() -> Result<(), Box<dyn std::error::Error>>
    {
        let original = document()?;
        let json = serde_json::to_string(&original)?;
        assert!(!json.contains("checkpoint"));
        let decoded: StoredCoordinatorDocument = serde_json::from_str(&json)?;
        assert_eq!(decoded.projection()?, original.projection()?);
        Ok(())
    }

    #[test]
    fn persisted_turnover_fences_old_writer() -> Result<(), Box<dyn std::error::Error>> {
        let mut document = document()?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_issue_01JADAPTER",
            1,
            1,
            StoredCoordinatorCommand::IssueLaunchIntent {
                launch_intent_id: "intent_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                now_ms: 10,
                expires_at_ms: 50,
            },
        ))?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_claim_01JADAPTER",
            2,
            2,
            StoredCoordinatorCommand::Claim {
                launch_intent_id: "intent_01JADAPTER".to_owned(),
                actor_id: "actor_01JADAPTER".to_owned(),
                device_id: "device_01JADAPTER".to_owned(),
                session_id: "session_01JADAPTER".to_owned(),
                fencing_token: "fence_01JADAPTER".to_owned(),
                now_ms: 11,
            },
        ))?;
        document.apply(StoredCoordinatorEnvelope::new(
            "idem_release_01JADAPTER",
            3,
            3,
            StoredCoordinatorCommand::Release {
                session_id: "session_01JADAPTER".to_owned(),
                epoch: 1,
                fencing_token: "fence_01JADAPTER".to_owned(),
                disposition: StoredReleaseDisposition::Clean,
                now_ms: 12,
            },
        ))?;

        let stale = document.apply(StoredCoordinatorEnvelope::new(
            "idem_stale_01JADAPTER",
            4,
            4,
            StoredCoordinatorCommand::Heartbeat {
                session_id: "session_01JADAPTER".to_owned(),
                epoch: 1,
                fencing_token: "fence_01JADAPTER".to_owned(),
                now_ms: 13,
            },
        ));
        assert!(matches!(stale, Err(CoordinatorAdapterError::Domain(_))));
        assert_eq!(document.journal_len(), 3);
        Ok(())
    }

    #[test]
    fn identity_mismatch_is_never_rebound() -> Result<(), Box<dyn std::error::Error>> {
        let document = document()?;
        assert_eq!(
            document.ensure_identity(
                &TenantId::parse("tenant_02JADAPTER")?,
                &ProfileId::parse("profile_01JADAPTER")?,
            ),
            Err(CoordinatorAdapterError::TenantMismatch)
        );
        Ok(())
    }
}
