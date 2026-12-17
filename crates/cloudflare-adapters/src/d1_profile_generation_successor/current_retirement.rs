//! The existing D1 generation-successor Catalog owner's exact cold CURRENT
//! retirement journal. No R2 effects or browser process ownership here.
//! A single immutable intent binds original-current recovery, successor CAS,
//! old exact descriptor, authentic device, and delayed R2 DELETE eligibility.

use super::D1ProfileGenerationSuccessorCommitJournal;
use application_ports::generation_objects::GenerationObjectCatalogReference;
use profile_platform_primitives::{ActorContext, DeviceId, TenantScope};
use serde::Deserialize;
use worker::{Error, Result, query};

const ADMIT: &str = r#"
INSERT INTO profile_generation_retirement_intents (
 tenant_id,profile_id,generation_id,observed_current_generation_id,
 expected_profile_version,object_key,metadata_digest,container_digest,
 current_object_key,current_metadata_digest,current_container_digest,
 sealed_current_native_sha256,restored_current_native_sha256,
 admitted_by_actor_id,admitted_by_device_id,admitted_at_ms,not_before_at_ms
) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
"#;

// Explicitly NO native Restore evidence: the all-zero 64-character marker is
// only valid together with STAGING_LEGACY_NO_NATIVE_RESTORE provenance. The
// Worker gates this method to a signed, staging-only tenant-owner request.
const NO_NATIVE_RESTORE_PROOF: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";
const ADMIT_STAGING_LEGACY: &str = r#"
INSERT INTO profile_generation_retirement_intents (
 tenant_id,profile_id,generation_id,observed_current_generation_id,
 expected_profile_version,object_key,metadata_digest,container_digest,
 current_object_key,current_metadata_digest,current_container_digest,
 sealed_current_native_sha256,restored_current_native_sha256,
 admitted_by_actor_id,admitted_by_device_id,admitted_at_ms,not_before_at_ms,
 admission_provenance
) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,'STAGING_LEGACY_NO_NATIVE_RESTORE')
"#;

const LOAD_EXACT: &str = r#"
SELECT generation_id,observed_current_generation_id,expected_profile_version,
 object_key,metadata_digest,container_digest,
 current_object_key,current_metadata_digest,current_container_digest,
 sealed_current_native_sha256,restored_current_native_sha256,
 admitted_by_actor_id,admitted_by_device_id,admission_provenance
FROM profile_generation_retirement_intents
WHERE tenant_id=? AND profile_id=? AND generation_id=?
"#;

// An admission may have succeeded before its HTTP response was lost.
// Re-observe the same native CURRENT proof, never a new deletion grant.
const OBSERVE_CURRENT_PROOF_ADMISSION: &str = r#"
SELECT generation_id FROM profile_generation_retirement_intents
WHERE tenant_id=? AND profile_id=? AND observed_current_generation_id=?
 AND expected_profile_version=?
 AND current_object_key=? AND current_metadata_digest=? AND current_container_digest=?
 AND sealed_current_native_sha256=? AND restored_current_native_sha256=?
 AND admitted_by_actor_id=? AND admitted_by_device_id=?
 AND admission_provenance='NATIVE_COLD_CURRENT'
LIMIT 1
"#;

const DUE: &str = r#"
SELECT tenant_id,profile_id,generation_id,object_key,metadata_digest,
 container_digest,not_before_at_ms
FROM profile_generation_retirement_intents
WHERE deleted_at_ms IS NULL AND not_before_at_ms <= ?
ORDER BY not_before_at_ms,tenant_id,profile_id,generation_id
LIMIT 8
"#;

const RECORD_ABSENCE: &str = r#"
UPDATE profile_generation_retirement_intents
SET deleted_at_ms=?
WHERE tenant_id=? AND profile_id=? AND generation_id=?
 AND object_key=? AND metadata_digest=? AND container_digest=?
 AND deleted_at_ms IS NULL AND not_before_at_ms <= ?
RETURNING generation_id
"#;

const REPLAY_ABSENCE: &str = r#"
SELECT generation_id FROM profile_generation_retirement_intents
WHERE tenant_id=? AND profile_id=? AND generation_id=?
 AND object_key=? AND metadata_digest=? AND container_digest=?
 AND deleted_at_ms IS NOT NULL
"#;

#[derive(Deserialize)]
struct Existing {
    generation_id: String,
    observed_current_generation_id: String,
    expected_profile_version: i64,
    object_key: String,
    metadata_digest: String,
    container_digest: String,
    current_object_key: String,
    current_metadata_digest: String,
    current_container_digest: String,
    sealed_current_native_sha256: String,
    restored_current_native_sha256: String,
    admitted_by_actor_id: String,
    admitted_by_device_id: String,
    admission_provenance: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DueCurrentRetirement {
    pub tenant_id: String,
    pub profile_id: String,
    pub generation_id: String,
    pub object_key: String,
    pub metadata_digest: String,
    pub container_digest: String,
    pub not_before_at_ms: i64,
}

// Hints for the signed device only. Never infer deletion from a missing
// grant or profile. The terminal readback and native CURRENT proof remain
// mandatory at the point of use, including after any pagination race.
const CLEANUP_CANDIDATES: &str = r#"
SELECT p.profile_id, p.active_generation_id AS generation_id,
       CASE WHEN p.status='DELETED' THEN d.expected_profile_version ELSE p.version END AS local_version,
       CASE WHEN p.status='DELETED' THEN p.version END AS deleted_version
FROM browser_profiles p
JOIN device_authorizations a
  ON a.tenant_id=p.tenant_id AND a.profile_id=p.profile_id
 AND a.generation_id=p.active_generation_id AND a.device_id=?1
LEFT JOIN profile_delete_commands d
  ON d.tenant_id=p.tenant_id AND d.profile_id=p.profile_id
WHERE p.tenant_id=?2 AND p.profile_id>?3 AND (
  (p.status='DELETED' AND ?4=1 AND d.expected_profile_version>0)
  OR (p.status='READY' AND a.status='ACTIVE' AND a.revoked_at_ms IS NULL
      AND (?4=1 OR EXISTS (
        SELECT 1 FROM profile_grants g WHERE g.tenant_id=p.tenant_id
          AND g.profile_id=p.profile_id AND g.actor_id=?5 AND g.role='PROFILE_OPERATOR'
      ))
      AND NOT EXISTS (
        SELECT 1 FROM profile_coordinator_projections j
        WHERE j.tenant_id=p.tenant_id AND j.profile_id=p.profile_id
          AND (j.coordinator_status<>'idle' OR j.pending_launch_intent_id IS NOT NULL)
      )
      AND EXISTS (
        SELECT 1 FROM profile_generation_successor_commands s
        JOIN device_authorizations old
          ON old.tenant_id=s.tenant_id AND old.profile_id=s.profile_id
         AND old.generation_id=s.base_generation_id AND old.device_id=a.device_id
        WHERE s.tenant_id=p.tenant_id AND s.profile_id=p.profile_id
          AND old.status='ACTIVE' AND old.revoked_at_ms IS NULL
          AND s.base_generation_id<>p.active_generation_id
          AND NOT EXISTS (
            SELECT 1 FROM device_authorizations other
            WHERE other.tenant_id=s.tenant_id AND other.profile_id=s.profile_id
              AND other.generation_id=s.base_generation_id AND other.status='ACTIVE'
              AND other.device_id<>a.device_id
          )
          AND NOT EXISTS (
            SELECT 1 FROM device_jobs job
            WHERE job.tenant_id=s.tenant_id AND job.profile_id=s.profile_id
              AND job.generation_id=s.base_generation_id
              AND job.status NOT IN ('SUCCEEDED','FAILED','CANCELLED')
          )
          AND NOT EXISTS (
            SELECT 1 FROM profile_generation_retirement_intents i
            WHERE i.tenant_id=s.tenant_id AND i.profile_id=s.profile_id
              AND i.generation_id=s.base_generation_id
          )
      ))
)
ORDER BY p.profile_id LIMIT ?6
"#;

#[derive(Deserialize)]
pub struct CleanupCandidate {
    pub profile_id: String,
    pub generation_id: String,
    pub local_version: u64,
    pub deleted_version: Option<u64>,
}

impl D1ProfileGenerationSuccessorCommitJournal {
    pub async fn cleanup_candidates(
        &self,
        actor: &ActorContext,
        device: &DeviceId,
        owner: bool,
        after: Option<&profile_platform_primitives::ProfileId>,
        limit: u32,
    ) -> Result<Vec<CleanupCandidate>> {
        query!(
            &self.database,
            CLEANUP_CANDIDATES,
            device.as_str(),
            actor.tenant_scope().tenant_id().as_str(),
            after.map_or("", |id| id.as_str()),
            i32::from(owner),
            actor.actor_id().as_str(),
            limit,
        )?
        .all()
        .await?
        .results::<CleanupCandidate>()
    }

    /// Worker must first validate BPGC metadata against verified CURRENT
    /// and the device's *independent* complete native cold-restore digest.
    /// The SQL trigger re-proves tenant/version/CURRENT, active binding,
    /// device grants, idle coordinator and absence of other-device recovery
    /// grants/jobs, then revokes only this machine's obsolete old grant.
    #[allow(clippy::too_many_arguments)]
    pub async fn admit_cold_current_retirement(
        &self,
        actor: &ActorContext,
        device: &DeviceId,
        old: &GenerationObjectCatalogReference,
        current: &GenerationObjectCatalogReference,
        expected_version: u64,
        sealed_native_sha256: &str,
        restored_native_sha256: &str,
        now_ms: u64,
    ) -> Result<()> {
        if old.profile_id() != current.profile_id()
            || old.generation_id() == current.generation_id()
            || sealed_native_sha256 != restored_native_sha256
        {
            return Err(invalid("invalid cold CURRENT retirement identity"));
        }
        let version = signed(expected_version)?;
        let now = signed(now_ms)?;
        let not_before = now
            .checked_add(360_000)
            .ok_or_else(|| invalid("cold retirement time overflow"))?;
        let tenant = actor.tenant_scope().tenant_id().as_str();
        let profile = current.profile_id().as_str();
        let old_id = old.generation_id().as_str();
        let result = query!(
            &self.database,
            ADMIT,
            tenant,
            profile,
            old_id,
            current.generation_id().as_str(),
            version,
            old.object_key(),
            old.metadata_digest(),
            old.container_digest(),
            current.object_key(),
            current.metadata_digest(),
            current.container_digest(),
            sealed_native_sha256,
            restored_native_sha256,
            actor.actor_id().as_str(),
            device.as_str(),
            now,
            not_before,
        )?
        .run()
        .await;
        if result.is_ok() {
            return Ok(());
        }
        // A lost HTTP reply is replay-safe only for an exact immutable D1
        // identity. Never grant a second DELETE on changed CURRENT/authority.
        let existing = query!(&self.database, LOAD_EXACT, tenant, profile, old_id)?
            .first::<Existing>(None)
            .await?;
        if let Some(row) = existing
            && row.generation_id == old_id
            && row.observed_current_generation_id == current.generation_id().as_str()
            && row.expected_profile_version == version
            && row.object_key == old.object_key()
            && row.metadata_digest == old.metadata_digest()
            && row.container_digest == old.container_digest()
            && row.current_object_key == current.object_key()
            && row.current_metadata_digest == current.metadata_digest()
            && row.current_container_digest == current.container_digest()
            && row.sealed_current_native_sha256 == sealed_native_sha256
            && row.restored_current_native_sha256 == restored_native_sha256
            && row.admitted_by_actor_id == actor.actor_id().as_str()
            && row.admitted_by_device_id == device.as_str()
            && row.admission_provenance == "NATIVE_COLD_CURRENT"
        {
            return Ok(());
        }
        Err(result
            .err()
            .unwrap_or_else(|| invalid("retirement admission missing")))
    }

    /// Read-only replay after the Worker has independently verified the same
    /// CURRENT proof. A prior exact intent remains evidence after R2 deletion.
    pub async fn observe_cold_current_retirement_admission(
        &self,
        actor: &ActorContext,
        device: &DeviceId,
        current: &GenerationObjectCatalogReference,
        expected_version: u64,
        native_sha256: &str,
    ) -> Result<bool> {
        Ok(query!(
            &self.database,
            OBSERVE_CURRENT_PROOF_ADMISSION,
            actor.tenant_scope().tenant_id().as_str(),
            current.profile_id().as_str(),
            current.generation_id().as_str(),
            signed(expected_version)?,
            current.object_key(),
            current.metadata_digest(),
            current.container_digest(),
            native_sha256,
            native_sha256,
            actor.actor_id().as_str(),
            device.as_str(),
        )?
        .first::<String>(Some("generation_id"))
        .await?
        .is_some())
    }

    /// Explicit historical staging admission for an already-saved VERIFIED
    /// nonCURRENT object. This never manufactures a native cold-Restore
    /// attestation. All durable authorization is rechecked by the D1 trigger,
    /// which atomically revokes the matching old device grant on INSERT.
    /// The R2 executor remains the existing delayed exact-key minute task.
    #[allow(clippy::too_many_arguments)]
    pub async fn admit_staging_legacy_retirement(
        &self,
        actor: &ActorContext,
        device: &DeviceId,
        old: &GenerationObjectCatalogReference,
        current: &GenerationObjectCatalogReference,
        expected_version: u64,
        now_ms: u64,
    ) -> Result<()> {
        if old.profile_id() != current.profile_id()
            || old.generation_id() == current.generation_id()
        {
            return Err(invalid("invalid staging historical retirement identity"));
        }
        let version = signed(expected_version)?;
        let now = signed(now_ms)?;
        let not_before = now
            .checked_add(360_000)
            .ok_or_else(|| invalid("staging historical retirement time overflow"))?;
        let tenant = actor.tenant_scope().tenant_id().as_str();
        let profile = current.profile_id().as_str();
        let old_id = old.generation_id().as_str();
        let result = query!(
            &self.database,
            ADMIT_STAGING_LEGACY,
            tenant,
            profile,
            old_id,
            current.generation_id().as_str(),
            version,
            old.object_key(),
            old.metadata_digest(),
            old.container_digest(),
            current.object_key(),
            current.metadata_digest(),
            current.container_digest(),
            NO_NATIVE_RESTORE_PROOF,
            NO_NATIVE_RESTORE_PROOF,
            actor.actor_id().as_str(),
            device.as_str(),
            now,
            not_before,
        )?
        .run()
        .await;
        if result.is_ok() {
            return Ok(());
        }
        let existing = query!(&self.database, LOAD_EXACT, tenant, profile, old_id)?
            .first::<Existing>(None)
            .await?;
        if let Some(row) = existing
            && row.generation_id == old_id
            && row.observed_current_generation_id == current.generation_id().as_str()
            && row.expected_profile_version == version
            && row.object_key == old.object_key()
            && row.metadata_digest == old.metadata_digest()
            && row.container_digest == old.container_digest()
            && row.current_object_key == current.object_key()
            && row.current_metadata_digest == current.metadata_digest()
            && row.current_container_digest == current.container_digest()
            && row.sealed_current_native_sha256 == NO_NATIVE_RESTORE_PROOF
            && row.restored_current_native_sha256 == NO_NATIVE_RESTORE_PROOF
            && row.admitted_by_actor_id == actor.actor_id().as_str()
            && row.admitted_by_device_id == device.as_str()
            && row.admission_provenance == "STAGING_LEGACY_NO_NATIVE_RESTORE"
        {
            return Ok(());
        }
        Err(result
            .err()
            .unwrap_or_else(|| invalid("staging historical retirement admission missing")))
    }

    /// The existing single Worker scheduler replays only D1-admitted, fully
    /// expired exact-key retirement intents. No separate cron is introduced.
    pub async fn due_cold_current_retirements(
        &self,
        now_ms: u64,
    ) -> Result<Vec<DueCurrentRetirement>> {
        query!(&self.database, DUE, signed(now_ms)?)?
            .all()
            .await?
            .results::<DueCurrentRetirement>()
    }

    /// Called only after the existing R2 adapter performed exact HEAD,
    /// DELETE and confirmed strongly consistent HEAD absence. A lost D1
    /// reply replays the same terminal receipt without another generation.
    pub async fn record_cold_retirement_absence(
        &self,
        scope: &TenantScope,
        old: &GenerationObjectCatalogReference,
        now_ms: u64,
    ) -> Result<()> {
        let tenant = scope.tenant_id().as_str();
        let profile = old.profile_id().as_str();
        let generation = old.generation_id().as_str();
        let now = signed(now_ms)?;
        let receipt = query!(
            &self.database,
            RECORD_ABSENCE,
            now,
            tenant,
            profile,
            generation,
            old.object_key(),
            old.metadata_digest(),
            old.container_digest(),
            now,
        )?
        .first::<String>(Some("generation_id"))
        .await?;
        if receipt.as_deref() == Some(generation) {
            return Ok(());
        }
        let previous = query!(
            &self.database,
            REPLAY_ABSENCE,
            tenant,
            profile,
            generation,
            old.object_key(),
            old.metadata_digest(),
            old.container_digest(),
        )?
        .first::<String>(Some("generation_id"))
        .await?;
        if previous.as_deref() == Some(generation) {
            Ok(())
        } else {
            Err(invalid("cold retirement absence receipt was not admitted"))
        }
    }
}

fn invalid(message: &str) -> Error {
    Error::RustError(message.to_owned())
}

fn signed(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| invalid("cold retirement integer overflow"))
}
