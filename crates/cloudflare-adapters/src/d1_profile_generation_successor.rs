mod current_retirement;
pub use current_retirement::{CleanupCandidate, DueCurrentRetirement};

use application_ports::generation_objects::{
    GenerationObjectCatalogReference, GenerationObjectDescriptor,
    VerifiedRetirementAncestorReferencePort,
};
use application_ports::generations::{GenerationPortError, GenerationPortErrorClass};
use application_ports::profile_generation_successor::{
    ProfileGenerationSuccessorCommitError, ProfileGenerationSuccessorCommitErrorClass,
    ProfileGenerationSuccessorCommitOutcome, ProfileGenerationSuccessorCommitPort,
    ProfileGenerationSuccessorCommitRequest, ProfileGenerationSuccessorObservationPort,
    ProfileGenerationSuccessorRetryDecisionPort,
};
use encrypted_generation_domain::canonical_generation_object_key;
use profile_platform_primitives::{
    ActorContext, DeviceId, FencingToken, GenerationId, ProfileId, TenantId, TenantScope,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use worker::d1::D1Database;
use worker::query;

const LOAD_RETENTION_PROFILE_VERSION: &str = r#"
SELECT version FROM browser_profiles
WHERE tenant_id = ? AND profile_id = ? AND status = 'READY'
  AND active_generation_id = ?
"#;

const LOAD_VERIFIED_RETIREMENT_ANCESTORS: &str = r#"
WITH RECURSIVE lineage(tenant_id, profile_id, generation_id, before_version) AS (
    SELECT profile.tenant_id, profile.profile_id, current.generation_id, profile.version
    FROM browser_profiles AS profile
    JOIN profile_generations AS current
      ON current.tenant_id = profile.tenant_id
     AND current.profile_id = profile.profile_id
     AND current.generation_id = profile.active_generation_id
    WHERE profile.tenant_id = ?
      AND profile.profile_id = ?
      AND profile.status = 'READY'
      AND profile.active_generation_id = ?
      AND current.status = 'VERIFIED'
      AND current.verification_reference IS NOT NULL
    UNION ALL
    SELECT command.tenant_id, command.profile_id, command.base_generation_id,
           command.expected_profile_version
    FROM lineage
    JOIN profile_generation_successor_commands AS command
      ON command.tenant_id = lineage.tenant_id
     AND command.profile_id = lineage.profile_id
     AND command.generation_id = lineage.generation_id
     AND command.expected_profile_version < lineage.before_version
)
SELECT base.generation_id, base.object_key, base.metadata_digest, base.container_digest
FROM lineage
JOIN profile_generations AS base
  ON base.tenant_id = lineage.tenant_id
 AND base.profile_id = lineage.profile_id
 AND base.generation_id = lineage.generation_id
JOIN device_authorizations AS own
  ON own.tenant_id = base.tenant_id
 AND own.profile_id = base.profile_id
 AND own.generation_id = base.generation_id
 AND own.device_id = ?
 AND own.status = 'ACTIVE'
 AND own.revoked_at_ms IS NULL
WHERE base.generation_id <> ?
  AND base.status = 'VERIFIED'
  AND base.verification_reference IS NOT NULL
  AND NOT EXISTS (
      SELECT 1 FROM profile_generation_retirement_intents AS retired
      WHERE retired.tenant_id = base.tenant_id AND retired.profile_id = base.profile_id
        AND retired.generation_id = base.generation_id
  )
  AND NOT EXISTS (
      SELECT 1 FROM device_authorizations AS other
      WHERE other.tenant_id = base.tenant_id AND other.profile_id = base.profile_id
        AND other.generation_id = base.generation_id AND other.status = 'ACTIVE'
        AND other.device_id <> own.device_id
  )
  AND NOT EXISTS (
      SELECT 1 FROM device_jobs AS job
      WHERE job.tenant_id = base.tenant_id AND job.profile_id = base.profile_id
        AND job.generation_id = base.generation_id
        AND job.status NOT IN ('SUCCEEDED', 'FAILED', 'CANCELLED')
  )
ORDER BY lineage.before_version ASC
LIMIT 16
"#;

#[derive(Deserialize)]
struct HistoricalPredecessorRow {
    generation_id: String,
    object_key: String,
    metadata_digest: String,
    container_digest: String,
}

const LOAD_SUCCESSOR: &str = r#"
SELECT
    command.command_actor_id,
    command.device_id,
    command.authority_kind,
    command.profile_id,
    command.base_generation_id,
    command.generation_id,
    command.object_key,
    command.metadata_digest,
    command.container_digest,
    command.container_bytes,
    command.expected_profile_version,
    command.coordinator_session_id,
    command.coordinator_fencing_token_digest,
    command.coordinator_epoch,
    command.coordinator_version,
    command.coordinator_sequence,
    command.executed_at_ms,
    profile.active_generation_id,
    profile.status AS profile_status,
    profile.version AS profile_version,
    generation.status AS generation_status,
    generation.version AS generation_version,
    generation.object_key AS generation_object_key,
    generation.metadata_digest AS generation_metadata_digest,
    generation.container_digest AS generation_container_digest,
    generation.verification_reference
FROM profile_generation_successor_commands AS command
LEFT JOIN browser_profiles AS profile
  ON profile.tenant_id = command.tenant_id
 AND profile.profile_id = command.profile_id
LEFT JOIN profile_generations AS generation
  ON generation.tenant_id = command.tenant_id
 AND generation.profile_id = command.profile_id
 AND generation.generation_id = command.generation_id
WHERE command.tenant_id = ?
  AND command.profile_id = ?
  AND command.base_generation_id = ?
"#;

/// One consistent D1 read: original verified base is still selected,
/// no journal row (including foreign or disputed) exists for this base,
/// and no generation with this candidate ID was previously registered.
const LOAD_UNAPPLIED_RETRY_DECISION: &str = r#"
SELECT EXISTS (
    SELECT 1 FROM browser_profiles AS profile
    JOIN profile_generations AS base
      ON base.tenant_id = profile.tenant_id
     AND base.profile_id = profile.profile_id
     AND base.generation_id = profile.active_generation_id
    WHERE profile.tenant_id = ?
      AND profile.profile_id = ?
      AND profile.status = 'READY'
      AND profile.active_generation_id = ?
      AND base.status = 'VERIFIED'
      AND base.verification_reference IS NOT NULL
      AND NOT EXISTS (
          SELECT 1 FROM profile_generation_successor_commands AS command
          WHERE command.tenant_id = profile.tenant_id
            AND command.profile_id = profile.profile_id
            AND command.base_generation_id = ?
      )
      AND NOT EXISTS (
          SELECT 1 FROM profile_generations AS candidate
          WHERE candidate.tenant_id = profile.tenant_id
            AND candidate.profile_id = profile.profile_id
            AND candidate.generation_id = ?
      )
) AS allowed
"#;

/// Single D1 read: original N is still verified and selected, no successor
/// command was applied. No candidate identity is fabricated for lone intent.
const LOAD_UNSEALED_LOCAL_UNSYNCED_RETRY_DECISION: &str = r#"
SELECT EXISTS (
    SELECT 1 FROM browser_profiles AS profile
    JOIN profile_generations AS base
      ON base.tenant_id = profile.tenant_id
     AND base.profile_id = profile.profile_id
     AND base.generation_id = profile.active_generation_id
    WHERE profile.tenant_id = ?
      AND profile.profile_id = ?
      AND profile.status = 'READY'
      AND profile.active_generation_id = ?
      AND base.status = 'VERIFIED'
      AND base.verification_reference IS NOT NULL
      AND NOT EXISTS (
          SELECT 1 FROM profile_generation_successor_commands AS command
          WHERE command.tenant_id = profile.tenant_id
            AND command.profile_id = profile.profile_id
            AND command.base_generation_id = ?
      )
) AS allowed
"#;

#[derive(Deserialize)]
struct UnappliedRetryDecisionRow {
    allowed: i64,
}

const INSERT_INTERACTIVE_SUCCESSOR: &str = r#"
INSERT INTO profile_generation_successor_commands (
    tenant_id,
    profile_id,
    base_generation_id,
    generation_id,
    command_actor_id,
    device_id,
    authority_kind,
    object_key,
    metadata_digest,
    container_digest,
    container_bytes,
    expected_profile_version,
    coordinator_session_id,
    coordinator_fencing_token_digest,
    coordinator_epoch,
    coordinator_version,
    coordinator_sequence,
    executed_at_ms
) VALUES (?, ?, ?, ?, ?, ?, 'INTERACTIVE_LAUNCH', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
RETURNING generation_id
"#;

// The existing D1 lifecycle owns the exact signed object inventory,
// including interrupted uploads that never reached generation registration.
// One row per immutable R2 key; renewing the same signature target extends
// its expiry but cannot switch to a different object or generation.
const RESERVE_GENERATION_UPLOAD_CAPABILITY: &str = r#"
INSERT INTO profile_generation_upload_reservations (
    tenant_id, profile_id, generation_id, object_key,
    metadata_digest, container_digest, source_mode, source_generation_id,
    expected_profile_version, issued_at_ms, expires_at_ms
) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT(tenant_id, profile_id, generation_id) DO UPDATE SET
    issued_at_ms = excluded.issued_at_ms,
    expires_at_ms = excluded.expires_at_ms
WHERE excluded.issued_at_ms >= profile_generation_upload_reservations.issued_at_ms
  AND excluded.object_key = profile_generation_upload_reservations.object_key
  AND excluded.metadata_digest = profile_generation_upload_reservations.metadata_digest
  AND excluded.container_digest = profile_generation_upload_reservations.container_digest
  AND excluded.source_mode = profile_generation_upload_reservations.source_mode
  AND excluded.source_generation_id IS profile_generation_upload_reservations.source_generation_id
  AND excluded.expected_profile_version = profile_generation_upload_reservations.expected_profile_version
RETURNING profile_id
"#;

pub struct D1ProfileGenerationSuccessorCommitJournal {
    database: D1Database,
}

impl D1ProfileGenerationSuccessorCommitJournal {
    #[must_use]
    pub const fn new(database: D1Database) -> Self {
        Self { database }
    }

    /// Register an R2 signed-PUT expiry with the D1 profile owner before
    /// returning its URL. One atomic UPSERT checks the CURRENT/DRAFT CAS and
    /// fails when deletion has frozen the profile. The signing timestamp was
    /// obtained before this reservation, so even a slow Worker response does
    /// not extend the recorded expiry.
    pub async fn reserve_generation_upload_capability(
        &self,
        actor: &ActorContext,
        descriptor: &GenerationObjectDescriptor,
        source_generation: Option<&GenerationId>,
        expected_profile_version: u64,
        signed_at: profile_platform_primitives::UnixMillis,
    ) -> Result<(), GenerationPortError> {
        let version =
            i64::try_from(expected_profile_version).map_err(|_| historical_integrity_failure())?;
        let issued =
            i64::try_from(signed_at.value()).map_err(|_| historical_integrity_failure())?;
        let expires = issued
            .checked_add(360_000)
            .ok_or_else(historical_integrity_failure)?;
        let source_mode = if source_generation.is_some() {
            "READY"
        } else {
            "DRAFT"
        };
        let original = source_generation.map(GenerationId::as_str);
        let reserved = query!(
            &self.database,
            RESERVE_GENERATION_UPLOAD_CAPABILITY,
            actor.tenant_scope().tenant_id().as_str(),
            descriptor.profile_id().as_str(),
            descriptor.generation_id().as_str(),
            descriptor.object_key(),
            descriptor.metadata_digest(),
            descriptor.container_digest(),
            source_mode,
            original,
            version,
            issued,
            expires,
        )
        .map_err(|_| historical_dependency_failure())?
        .first::<String>(Some("profile_id"))
        .await
        .map_err(|_| historical_dependency_failure())?;
        match reserved {
            Some(value) if value == descriptor.profile_id().as_str() => Ok(()),
            _ => Err(historical_integrity_failure()),
        }
    }

    async fn load(
        &self,
        tenant_id: &TenantId,
        profile_id: &ProfileId,
        base_generation_id: &GenerationId,
    ) -> Result<Option<SuccessorRow>, ProfileGenerationSuccessorCommitError> {
        query!(
            &self.database,
            LOAD_SUCCESSOR,
            tenant_id.as_str(),
            profile_id.as_str(),
            base_generation_id.as_str(),
        )
        .map_err(|_| dependency_failure())?
        .first::<SuccessorRow>(None)
        .await
        .map_err(|_| dependency_failure())
    }

    async fn apply_interactive(
        &self,
        actor: &ActorContext,
        request: &ProfileGenerationSuccessorCommitRequest,
    ) -> Result<ProfileGenerationSuccessorCommitOutcome, ProfileGenerationSuccessorCommitError>
    {
        validate_request(actor, request)?;
        let token_digest = fencing_token_digest(request.coordinator().fencing_token());

        if let Some(row) = self
            .load(
                actor.tenant_scope().tenant_id(),
                request.profile_id(),
                request.base_generation_id(),
            )
            .await?
        {
            return classify_existing(&row, actor, request, &token_digest);
        }

        let object = request.object();
        let container_bytes = u64_to_i64(object.container_bytes())?;
        let expected_profile_version = u64_to_i64(request.expected_profile_version().value())?;
        let coordinator_epoch = u64_to_i64(request.coordinator().epoch())?;
        let coordinator_version = u64_to_i64(request.coordinator().coordinator_version())?;
        let coordinator_sequence = u64_to_i64(request.coordinator().coordinator_sequence())?;
        let executed_at_ms = u64_to_i64(request.observed_at().value())?;

        let insert = query!(
            &self.database,
            INSERT_INTERACTIVE_SUCCESSOR,
            actor.tenant_scope().tenant_id().as_str(),
            request.profile_id().as_str(),
            request.base_generation_id().as_str(),
            object.generation_id().as_str(),
            actor.actor_id().as_str(),
            request.device_id().as_str(),
            object.object_key(),
            object.metadata_digest(),
            object.container_digest(),
            container_bytes,
            expected_profile_version,
            request.coordinator().session_id().as_str(),
            token_digest.as_str(),
            coordinator_epoch,
            coordinator_version,
            coordinator_sequence,
            executed_at_ms,
        )
        .map_err(|_| dependency_failure())?
        .first::<String>(Some("generation_id"))
        .await;

        match insert {
            Ok(Some(_)) => {
                let row = self
                    .load(
                        actor.tenant_scope().tenant_id(),
                        request.profile_id(),
                        request.base_generation_id(),
                    )
                    .await?
                    .ok_or_else(integrity_failure)?;
                if exact_row(&row, actor, request, &token_digest) && committed_state_is_exact(&row)
                {
                    Ok(ProfileGenerationSuccessorCommitOutcome::Activated)
                } else {
                    Err(integrity_failure())
                }
            }
            Ok(None) => Err(integrity_failure()),
            Err(error) => {
                if let Some(row) = self
                    .load(
                        actor.tenant_scope().tenant_id(),
                        request.profile_id(),
                        request.base_generation_id(),
                    )
                    .await?
                {
                    return classify_existing(&row, actor, request, &token_digest);
                }
                Err(classify_insert_failure(&error.to_string()))
            }
        }
    }
}

impl D1ProfileGenerationSuccessorCommitJournal {
    /// CURRENT version for a single guarded retirement admission.
    pub async fn load_retention_profile_version(
        &self,
        scope: &TenantScope,
        profile_id: &ProfileId,
        current: &GenerationId,
    ) -> Result<Option<u64>, GenerationPortError> {
        let version = query!(
            &self.database,
            LOAD_RETENTION_PROFILE_VERSION,
            scope.tenant_id().as_str(),
            profile_id.as_str(),
            current.as_str(),
        )
        .map_err(|_| historical_dependency_failure())?
        .first::<i64>(Some("version"))
        .await
        .map_err(|_| historical_dependency_failure())?;
        version
            .map(|v| u64::try_from(v).map_err(|_| historical_integrity_failure()))
            .transpose()
    }
}

impl VerifiedRetirementAncestorReferencePort for D1ProfileGenerationSuccessorCommitJournal {
    async fn load_verified_retirement_ancestors(
        &self,
        scope: &TenantScope,
        profile_id: &ProfileId,
        current_generation_id: &GenerationId,
        device_id: &DeviceId,
    ) -> Result<Vec<GenerationObjectCatalogReference>, GenerationPortError> {
        // Oldest eligible ancestors first. The immutable journal survives R2
        // removal of intermediate generations; a rapid reopen cannot strand an
        // earlier ancestor. The D1 admission trigger repeats all safety checks.
        let rows = query!(
            &self.database,
            LOAD_VERIFIED_RETIREMENT_ANCESTORS,
            scope.tenant_id().as_str(),
            profile_id.as_str(),
            current_generation_id.as_str(),
            device_id.as_str(),
            current_generation_id.as_str(),
        )
        .map_err(|_| historical_dependency_failure())?
        .all()
        .await
        .map_err(|_| historical_dependency_failure())?
        .results::<HistoricalPredecessorRow>()
        .map_err(|_| historical_dependency_failure())?;
        rows.into_iter()
            .map(|row| historical_reference_from_row(row, scope, profile_id, current_generation_id))
            .collect()
    }
}

fn historical_reference_from_row(
    row: HistoricalPredecessorRow,
    scope: &TenantScope,
    profile_id: &ProfileId,
    current_generation_id: &GenerationId,
) -> Result<GenerationObjectCatalogReference, GenerationPortError> {
    let generation_id =
        GenerationId::parse(row.generation_id).map_err(|_| historical_integrity_failure())?;
    if generation_id == *current_generation_id
        || row.object_key
            != canonical_generation_object_key(scope.tenant_id(), profile_id, &generation_id)
        || !is_sha256_hex(&row.metadata_digest)
        || !is_sha256_hex(&row.container_digest)
    {
        return Err(historical_integrity_failure());
    }
    Ok(GenerationObjectCatalogReference::new(
        profile_id.clone(),
        generation_id,
        row.object_key,
        row.metadata_digest,
        row.container_digest,
    ))
}

const fn historical_dependency_failure() -> GenerationPortError {
    GenerationPortError::new(GenerationPortErrorClass::DependencyUnavailable)
}

const fn historical_integrity_failure() -> GenerationPortError {
    GenerationPortError::new(GenerationPortErrorClass::IntegrityFailure)
}

impl ProfileGenerationSuccessorCommitPort for D1ProfileGenerationSuccessorCommitJournal {
    async fn commit_profile_generation_successor(
        &self,
        actor: &ActorContext,
        request: &ProfileGenerationSuccessorCommitRequest,
    ) -> Result<ProfileGenerationSuccessorCommitOutcome, ProfileGenerationSuccessorCommitError>
    {
        self.apply_interactive(actor, request).await
    }
}

/// Exact read-only reconciliation after an unknown response or Bridge crash.
///
/// Positive means the original journal row belongs to the current actor and
/// device and its immutable object remains the active VERIFIED generation.
/// Never replays the expired original session/fence or writes D1.
impl ProfileGenerationSuccessorObservationPort for D1ProfileGenerationSuccessorCommitJournal {
    async fn exact_successor_is_committed_active(
        &self,
        actor: &ActorContext,
        device_id: &DeviceId,
        profile_id: &ProfileId,
        base_generation_id: &GenerationId,
        object: &GenerationObjectDescriptor,
    ) -> Result<Option<u64>, ProfileGenerationSuccessorCommitError> {
        if object.profile_id() != profile_id
            || object.generation_id() == base_generation_id
            || object.object_key()
                != format!(
                    "tenants/{}/profiles/{}/generations/{}.bpgc",
                    actor.tenant_scope().tenant_id().as_str(),
                    profile_id.as_str(),
                    object.generation_id().as_str(),
                )
            || object.container_bytes() == 0
            || !is_sha256_hex(object.metadata_digest())
            || !is_sha256_hex(object.container_digest())
        {
            return Err(integrity_failure());
        }
        let Some(row) = self
            .load(
                actor.tenant_scope().tenant_id(),
                profile_id,
                base_generation_id,
            )
            .await?
        else {
            return Ok(None);
        };
        Ok(observed_successor_profile_version(
            &row,
            actor,
            device_id,
            profile_id,
            base_generation_id,
            object,
        ))
    }
}

impl ProfileGenerationSuccessorRetryDecisionPort for D1ProfileGenerationSuccessorCommitJournal {
    async fn exact_unapplied_successor_is_retryable(
        &self,
        actor: &ActorContext,
        profile_id: &ProfileId,
        base_generation_id: &GenerationId,
        object: &GenerationObjectDescriptor,
    ) -> Result<bool, ProfileGenerationSuccessorCommitError> {
        if object.profile_id() != profile_id
            || object.generation_id() == base_generation_id
            || object.object_key()
                != format!(
                    "tenants/{}/profiles/{}/generations/{}.bpgc",
                    actor.tenant_scope().tenant_id().as_str(),
                    profile_id.as_str(),
                    object.generation_id().as_str(),
                )
            || object.container_bytes() == 0
            || !is_sha256_hex(object.metadata_digest())
            || !is_sha256_hex(object.container_digest())
        {
            return Err(integrity_failure());
        }
        let result = query!(
            &self.database,
            LOAD_UNAPPLIED_RETRY_DECISION,
            actor.tenant_scope().tenant_id().as_str(),
            profile_id.as_str(),
            base_generation_id.as_str(),
            base_generation_id.as_str(),
            object.generation_id().as_str(),
        )
        .map_err(|_| dependency_failure())?
        .first::<UnappliedRetryDecisionRow>(None)
        .await
        .map_err(|_| dependency_failure())?
        .ok_or_else(integrity_failure)?;
        match result.allowed {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(integrity_failure()),
        }
    }

    async fn unsealed_local_unsynced_is_retryable(
        &self,
        actor: &ActorContext,
        profile_id: &ProfileId,
        base_generation_id: &GenerationId,
    ) -> Result<bool, ProfileGenerationSuccessorCommitError> {
        let row = query!(
            &self.database,
            LOAD_UNSEALED_LOCAL_UNSYNCED_RETRY_DECISION,
            actor.tenant_scope().tenant_id().as_str(),
            profile_id.as_str(),
            base_generation_id.as_str(),
            base_generation_id.as_str(),
        )
        .map_err(|_| dependency_failure())?
        .first::<UnappliedRetryDecisionRow>(None)
        .await
        .map_err(|_| dependency_failure())?
        .ok_or_else(integrity_failure)?;
        match row.allowed {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(integrity_failure()),
        }
    }
}

/// Shares the same VERIFIED active pointer proof as idempotent commit, but
/// checks only immutable journal fields and *current* caller identity.
/// No persisted original lease token is ever required.
fn observed_successor_is_exact(
    row: &SuccessorRow,
    actor: &ActorContext,
    device_id: &DeviceId,
    profile_id: &ProfileId,
    base_generation_id: &GenerationId,
    object: &GenerationObjectDescriptor,
) -> bool {
    row.authority_kind == "INTERACTIVE_LAUNCH"
        && row.command_actor_id == actor.actor_id().as_str()
        && row.device_id == device_id.as_str()
        && row.profile_id == profile_id.as_str()
        && row.base_generation_id == base_generation_id.as_str()
        && row.generation_id == object.generation_id().as_str()
        && row.object_key == object.object_key()
        && row.metadata_digest == object.metadata_digest()
        && row.container_digest == object.container_digest()
        && i64_matches_u64(row.container_bytes, object.container_bytes())
        && committed_state_is_exact(row)
}

fn observed_successor_profile_version(
    row: &SuccessorRow,
    actor: &ActorContext,
    device_id: &DeviceId,
    profile_id: &ProfileId,
    base_generation_id: &GenerationId,
    object: &GenerationObjectDescriptor,
) -> Option<u64> {
    observed_successor_is_exact(
        row,
        actor,
        device_id,
        profile_id,
        base_generation_id,
        object,
    )
    .then(|| non_negative_u64(row.expected_profile_version))
    .flatten()
}

#[derive(Deserialize)]
struct SuccessorRow {
    command_actor_id: String,
    device_id: String,
    authority_kind: String,
    profile_id: String,
    base_generation_id: String,
    generation_id: String,
    object_key: String,
    metadata_digest: String,
    container_digest: String,
    container_bytes: i64,
    expected_profile_version: i64,
    coordinator_session_id: String,
    coordinator_fencing_token_digest: String,
    coordinator_epoch: i64,
    coordinator_version: i64,
    coordinator_sequence: i64,
    executed_at_ms: i64,
    active_generation_id: Option<String>,
    profile_status: Option<String>,
    profile_version: Option<i64>,
    generation_status: Option<String>,
    generation_version: Option<i64>,
    generation_object_key: Option<String>,
    generation_metadata_digest: Option<String>,
    generation_container_digest: Option<String>,
    verification_reference: Option<String>,
}

fn classify_existing(
    row: &SuccessorRow,
    actor: &ActorContext,
    request: &ProfileGenerationSuccessorCommitRequest,
    token_digest: &str,
) -> Result<ProfileGenerationSuccessorCommitOutcome, ProfileGenerationSuccessorCommitError> {
    if !exact_row(row, actor, request, token_digest) || !committed_state_is_exact(row) {
        return Err(version_conflict());
    }
    Ok(ProfileGenerationSuccessorCommitOutcome::AlreadyActive)
}

fn exact_row(
    row: &SuccessorRow,
    actor: &ActorContext,
    request: &ProfileGenerationSuccessorCommitRequest,
    token_digest: &str,
) -> bool {
    let object = request.object();
    row.authority_kind == "INTERACTIVE_LAUNCH"
        && row.command_actor_id == actor.actor_id().as_str()
        && row.device_id == request.device_id().as_str()
        && row.profile_id == request.profile_id().as_str()
        && row.base_generation_id == request.base_generation_id().as_str()
        && row.generation_id == object.generation_id().as_str()
        && row.object_key == object.object_key()
        && row.metadata_digest == object.metadata_digest()
        && row.container_digest == object.container_digest()
        && i64_matches_u64(row.container_bytes, object.container_bytes())
        && i64_matches_u64(
            row.expected_profile_version,
            request.expected_profile_version().value(),
        )
        && row.coordinator_session_id == request.coordinator().session_id().as_str()
        && row.coordinator_fencing_token_digest == token_digest
        && i64_matches_u64(row.coordinator_epoch, request.coordinator().epoch())
        && i64_matches_u64(
            row.coordinator_version,
            request.coordinator().coordinator_version(),
        )
        && i64_matches_u64(
            row.coordinator_sequence,
            request.coordinator().coordinator_sequence(),
        )
        && i64_matches_u64(row.executed_at_ms, request.observed_at().value())
}

fn committed_state_is_exact(row: &SuccessorRow) -> bool {
    let Some(expected_profile_version) =
        non_negative_u64(row.expected_profile_version).and_then(|value| value.checked_add(1))
    else {
        return false;
    };
    let expected_verification = format!("r2sha256:{}", row.container_digest);

    row.active_generation_id.as_deref() == Some(row.generation_id.as_str())
        && row.profile_status.as_deref() == Some("READY")
        && row
            .profile_version
            .is_some_and(|value| i64_matches_u64(value, expected_profile_version))
        && row.generation_status.as_deref() == Some("VERIFIED")
        && row.generation_version == Some(2)
        && row.generation_object_key.as_deref() == Some(row.object_key.as_str())
        && row.generation_metadata_digest.as_deref() == Some(row.metadata_digest.as_str())
        && row.generation_container_digest.as_deref() == Some(row.container_digest.as_str())
        && row.verification_reference.as_deref() == Some(expected_verification.as_str())
}

fn validate_request(
    actor: &ActorContext,
    request: &ProfileGenerationSuccessorCommitRequest,
) -> Result<(), ProfileGenerationSuccessorCommitError> {
    let object = request.object();
    let expected_coordinator_version = request
        .coordinator()
        .coordinator_sequence()
        .checked_add(1)
        .ok_or_else(integrity_failure)?;
    let canonical = format!(
        "tenants/{}/profiles/{}/generations/{}.bpgc",
        actor.tenant_scope().tenant_id().as_str(),
        request.profile_id().as_str(),
        object.generation_id().as_str(),
    );
    if object.profile_id() != request.profile_id()
        || object.generation_id() == request.base_generation_id()
        || object.object_key() != canonical
        || object.container_bytes() == 0
        || !is_sha256_hex(object.metadata_digest())
        || !is_sha256_hex(object.container_digest())
        || request
            .expected_profile_version()
            .value()
            .checked_add(1)
            .is_none()
        || request.coordinator().epoch() == 0
        || request.coordinator().coordinator_sequence() == 0
        || request.coordinator().coordinator_version() != expected_coordinator_version
    {
        return Err(integrity_failure());
    }
    Ok(())
}

fn fencing_token_digest(token: &FencingToken) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"profile-generation-successor-fencing-token-v1\n");
    hasher.update(token.as_str().as_bytes());
    hex_digest(hasher.finalize().into())
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn hex_digest(bytes: [u8; 32]) -> String {
    let mut output = String::with_capacity(64);
    for byte in bytes {
        use core::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn u64_to_i64(value: u64) -> Result<i64, ProfileGenerationSuccessorCommitError> {
    i64::try_from(value).map_err(|_| integrity_failure())
}

fn non_negative_u64(value: i64) -> Option<u64> {
    u64::try_from(value).ok()
}

fn i64_matches_u64(left: i64, right: u64) -> bool {
    non_negative_u64(left) == Some(right)
}

fn classify_insert_failure(message: &str) -> ProfileGenerationSuccessorCommitError {
    if message.contains("profile_generation_successor_actor_inactive")
        || message.contains("profile_generation_successor_profile_access_denied")
        || message.contains("profile_generation_successor_device_binding_mismatch")
        || message.contains("profile_generation_successor_device_authorization_stale")
        || message.contains("profile_generation_successor_coordinator_stale")
    {
        return stale_authority();
    }
    if message.contains("profile_generation_successor_base_generation_stale")
        || message.contains("profile_generation_successor_candidate_exists")
        || message.contains("UNIQUE constraint failed")
    {
        return version_conflict();
    }
    if message.contains("CHECK constraint failed")
        || message.contains("FOREIGN KEY constraint failed")
        || message.contains("profile_generation_successor_device_job_authority_missing")
        || message.contains("profile_generation_insert_not_governed")
        || message.contains("profile_generation_transition_not_governed")
        || message.contains("profile_generation_activation_not_governed")
        || message.contains("profile_generation_successor_verify_incomplete")
        || message.contains("profile_generation_successor_activate_incomplete")
    {
        return integrity_failure();
    }
    dependency_failure()
}

const fn stale_authority() -> ProfileGenerationSuccessorCommitError {
    ProfileGenerationSuccessorCommitError::new(
        ProfileGenerationSuccessorCommitErrorClass::StaleAuthority,
    )
}

const fn version_conflict() -> ProfileGenerationSuccessorCommitError {
    ProfileGenerationSuccessorCommitError::new(
        ProfileGenerationSuccessorCommitErrorClass::VersionConflict,
    )
}

const fn integrity_failure() -> ProfileGenerationSuccessorCommitError {
    ProfileGenerationSuccessorCommitError::new(
        ProfileGenerationSuccessorCommitErrorClass::IntegrityFailure,
    )
}

const fn dependency_failure() -> ProfileGenerationSuccessorCommitError {
    ProfileGenerationSuccessorCommitError::new(
        ProfileGenerationSuccessorCommitErrorClass::DependencyUnavailable,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        SuccessorRow, is_sha256_hex, observed_successor_is_exact,
        observed_successor_profile_version, validate_request,
    };
    use application_ports::generation_objects::GenerationObjectDescriptor;
    use application_ports::profile_generation_successor::{
        ProfileGenerationCommitWitness, ProfileGenerationSuccessorCommitRequest,
    };
    use profile_platform_primitives::{
        ActorContext, ActorId, AggregateVersion, CorrelationId, DeviceId, FencingToken,
        GenerationId, ProfileId, SessionId, TenantId, TenantScope, UnixMillis,
    };

    #[test]
    fn retirement_discovery_follows_exact_current_lineage_and_filters_candidates() {
        let query = super::LOAD_VERIFIED_RETIREMENT_ANCESTORS;
        assert!(query.contains("WITH RECURSIVE lineage"));
        assert!(query.contains("profile.active_generation_id = ?"));
        assert!(query.contains("profile.status = 'READY'"));
        assert!(query.contains("current.status = 'VERIFIED'"));
        assert!(query.contains("base.status = 'VERIFIED'"));
        assert!(query.contains("command.generation_id = lineage.generation_id"));
        assert!(query.contains("command.expected_profile_version < lineage.before_version"));
        assert!(query.contains("base.generation_id <> ?"));
        assert!(query.contains("own.device_id = ?"));
        assert!(query.contains("other.device_id <> own.device_id"));
        assert!(query.contains("profile_generation_retirement_intents AS retired"));
        assert!(query.contains("device_jobs AS job"));
        assert!(query.contains("LIMIT 16"));
        assert!(!query.contains("DELETE "));
        assert!(!query.contains("UPDATE "));
    }

    #[test]
    fn lone_unsynced_base_read_requires_selected_verified_pointer_and_no_journal() {
        let sql = super::LOAD_UNSEALED_LOCAL_UNSYNCED_RETRY_DECISION;
        assert!(sql.contains("profile.active_generation_id = ?"));
        assert!(sql.contains("profile.status = 'READY'"));
        assert!(sql.contains("base.status = 'VERIFIED'"));
        assert!(sql.contains("base.verification_reference IS NOT NULL"));
        assert!(sql.contains("NOT EXISTS"));
        assert!(sql.contains("command.base_generation_id = ?"));
        assert!(!sql.contains("candidate.generation_id"));
    }

    #[test]
    fn retry_decision_requires_exact_base_and_unapplied_journal() {
        let statement = super::LOAD_UNAPPLIED_RETRY_DECISION;
        assert!(statement.contains("profile.active_generation_id = ?"));
        assert!(statement.contains("profile.status = 'READY'"));
        assert!(statement.contains("base.status = 'VERIFIED'"));
        assert!(statement.contains("base.verification_reference IS NOT NULL"));
        assert!(statement.contains("profile_generation_successor_commands AS command"));
        assert!(statement.contains("command.base_generation_id = ?"));
        assert!(statement.contains("profile_generations AS candidate"));
        assert!(statement.contains("candidate.generation_id = ?"));
    }

    #[test]
    fn read_only_observer_needs_exact_actor_device_descriptor_and_verified_pointer()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant = TenantId::parse("tenant_observer_01")?;
        let profile = ProfileId::parse("profile_observer_01")?;
        let base = GenerationId::parse("generation_observer_base_01")?;
        let successor = GenerationId::parse("generation_observer_next_01")?;
        let device = DeviceId::parse("device_observer_01")?;
        let actor = ActorContext::new(
            TenantScope::new(tenant.clone()),
            ActorId::parse("actor_observer_01")?,
            CorrelationId::parse("corr_observer_01")?,
        );
        let object = GenerationObjectDescriptor::new(
            profile.clone(),
            successor.clone(),
            format!(
                "tenants/{}/profiles/{}/generations/{}.bpgc",
                tenant.as_str(),
                profile.as_str(),
                successor.as_str(),
            ),
            "a".repeat(64),
            "b".repeat(64),
            4096,
        );
        let mut row = SuccessorRow {
            command_actor_id: actor.actor_id().as_str().to_owned(),
            device_id: device.as_str().to_owned(),
            authority_kind: "INTERACTIVE_LAUNCH".to_owned(),
            profile_id: profile.as_str().to_owned(),
            base_generation_id: base.as_str().to_owned(),
            generation_id: successor.as_str().to_owned(),
            object_key: object.object_key().to_owned(),
            metadata_digest: object.metadata_digest().to_owned(),
            container_digest: object.container_digest().to_owned(),
            container_bytes: 4096,
            expected_profile_version: 7,
            coordinator_session_id: "session_observer_01".to_owned(),
            coordinator_fencing_token_digest: "f".repeat(64),
            coordinator_epoch: 3,
            coordinator_version: 11,
            coordinator_sequence: 10,
            executed_at_ms: 100,
            active_generation_id: Some(successor.as_str().to_owned()),
            profile_status: Some("READY".to_owned()),
            profile_version: Some(8),
            generation_status: Some("VERIFIED".to_owned()),
            generation_version: Some(2),
            generation_object_key: Some(object.object_key().to_owned()),
            generation_metadata_digest: Some(object.metadata_digest().to_owned()),
            generation_container_digest: Some(object.container_digest().to_owned()),
            verification_reference: Some(format!("r2sha256:{}", object.container_digest())),
        };
        assert!(observed_successor_is_exact(
            &row, &actor, &device, &profile, &base, &object,
        ));
        assert_eq!(
            observed_successor_profile_version(&row, &actor, &device, &profile, &base, &object),
            Some(7)
        );
        assert!(!observed_successor_is_exact(
            &row,
            &actor,
            &DeviceId::parse("device_foreign_observer_01")?,
            &profile,
            &base,
            &object,
        ));
        assert_eq!(
            observed_successor_profile_version(
                &row,
                &actor,
                &DeviceId::parse("device_foreign_observer_01")?,
                &profile,
                &base,
                &object,
            ),
            None
        );
        let foreign = ActorContext::new(
            TenantScope::new(tenant),
            ActorId::parse("actor_foreign_observer_01")?,
            CorrelationId::parse("corr_foreign_observer_01")?,
        );
        assert!(!observed_successor_is_exact(
            &row, &foreign, &device, &profile, &base, &object,
        ));
        row.container_digest = "c".repeat(64);
        assert!(!observed_successor_is_exact(
            &row, &actor, &device, &profile, &base, &object,
        ));
        row.container_digest = object.container_digest().to_owned();
        row.profile_status = Some("IN_USE".to_owned());
        assert!(!observed_successor_is_exact(
            &row, &actor, &device, &profile, &base, &object,
        ));
        row.profile_status = Some("READY".to_owned());
        row.generation_status = Some("QUARANTINED".to_owned());
        assert!(!observed_successor_is_exact(
            &row, &actor, &device, &profile, &base, &object,
        ));
        row.generation_status = Some("VERIFIED".to_owned());
        row.expected_profile_version = 6;
        assert_eq!(
            observed_successor_profile_version(&row, &actor, &device, &profile, &base, &object),
            None,
            "the active Profile version must be exactly expected+1"
        );
        Ok(())
    }

    #[test]
    fn request_requires_exact_successor_and_coordinator_shape()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant_id = TenantId::parse("tenant_successor_01")?;
        let profile_id = ProfileId::parse("profile_successor_01")?;
        let actor = ActorContext::new(
            TenantScope::new(tenant_id.clone()),
            ActorId::parse("actor_successor_01")?,
            CorrelationId::parse("corr_successor_01")?,
        );
        let request = ProfileGenerationSuccessorCommitRequest::new(
            DeviceId::parse("device_successor_01")?,
            profile_id.clone(),
            GenerationId::parse("generation_successor_base_01")?,
            GenerationObjectDescriptor::new(
                profile_id.clone(),
                GenerationId::parse("generation_successor_next_01")?,
                format!(
                    "tenants/{}/profiles/{}/generations/generation_successor_next_01.bpgc",
                    tenant_id.as_str(),
                    profile_id.as_str(),
                ),
                "a".repeat(64),
                "b".repeat(64),
                4096,
            ),
            AggregateVersion::new(7)?,
            ProfileGenerationCommitWitness::new(
                SessionId::parse("session_successor_01")?,
                FencingToken::parse("fence_successor_01")?,
                3,
                11,
                10,
            ),
            UnixMillis::new(100),
        );
        assert!(validate_request(&actor, &request).is_ok());
        assert!(is_sha256_hex(&"a".repeat(64)));
        assert!(!is_sha256_hex(&"A".repeat(64)));
        Ok(())
    }
}
