-- Staging-only historical generation retention reuses the existing D1
-- exact-key retirement journal, one-way receipts and minute R2 executor.
-- This is an additive mode, not another GC registry or native Restore claim.
-- All-zero SHA fields are an explicit NO_NATIVE_RESTORE marker exclusively
-- for this provenance. Such a row is NEVER a native cold-Restore attestation.
ALTER TABLE profile_generation_retirement_intents
ADD COLUMN admission_provenance TEXT NOT NULL DEFAULT 'NATIVE_COLD_CURRENT'
CHECK (
  (admission_provenance='NATIVE_COLD_CURRENT'
   AND sealed_current_native_sha256<>'0000000000000000000000000000000000000000000000000000000000000000')
  OR (admission_provenance='STAGING_LEGACY_NO_NATIVE_RESTORE'
      AND sealed_current_native_sha256='0000000000000000000000000000000000000000000000000000000000000000'
      AND restored_current_native_sha256='0000000000000000000000000000000000000000000000000000000000000000')
);

-- The 0042 trigger used an INNER JOIN on the immediate successor. The
-- historical mode instead proves same-device current authorization, exact
-- immutable old/current descriptors, and owner scope. The normal native mode
-- retains the immediate-successor requirement and independent Worker proof.
DROP TRIGGER profile_generation_retirement_validate;
CREATE TRIGGER profile_generation_retirement_validate
BEFORE INSERT ON profile_generation_retirement_intents
FOR EACH ROW
BEGIN
  SELECT RAISE(ABORT,'cold_current_retirement_not_authorized')
  WHERE NOT EXISTS (
    SELECT 1
    FROM browser_profiles AS profile
    JOIN profile_generations AS current
      ON current.tenant_id=profile.tenant_id
     AND current.profile_id=profile.profile_id
     AND current.generation_id=profile.active_generation_id
    JOIN profile_generations AS old
      ON old.tenant_id=profile.tenant_id
     AND old.profile_id=profile.profile_id
     AND old.generation_id=NEW.generation_id
    JOIN memberships AS actor
      ON actor.tenant_id=profile.tenant_id
     AND actor.actor_id=NEW.admitted_by_actor_id
    JOIN device_actor_bindings AS binding
      ON binding.tenant_id=actor.tenant_id
     AND binding.actor_id=actor.actor_id
     AND binding.device_id=NEW.admitted_by_device_id
    JOIN device_authorizations AS current_grant
      ON current_grant.tenant_id=profile.tenant_id
     AND current_grant.profile_id=profile.profile_id
     AND current_grant.generation_id=current.generation_id
     AND current_grant.device_id=NEW.admitted_by_device_id
    JOIN device_authorizations AS old_grant
      ON old_grant.tenant_id=profile.tenant_id
     AND old_grant.profile_id=profile.profile_id
     AND old_grant.generation_id=old.generation_id
     AND old_grant.device_id=NEW.admitted_by_device_id
    WHERE profile.tenant_id=NEW.tenant_id
      AND profile.profile_id=NEW.profile_id
      AND profile.status='READY'
      AND profile.version=NEW.expected_profile_version
      AND profile.active_generation_id=NEW.observed_current_generation_id
      AND profile.updated_at_ms<=NEW.admitted_at_ms
      AND current.status='VERIFIED'
      AND current.verification_reference IS NOT NULL
      AND current.object_key=NEW.current_object_key
      AND current.metadata_digest=NEW.current_metadata_digest
      AND current.container_digest=NEW.current_container_digest
      AND current.updated_at_ms<=NEW.admitted_at_ms
      AND old.status='VERIFIED'
      AND old.verification_reference IS NOT NULL
      AND old.object_key=NEW.object_key
      AND old.metadata_digest=NEW.metadata_digest
      AND old.container_digest=NEW.container_digest
      AND old.updated_at_ms<=NEW.admitted_at_ms
      AND actor.status='ACTIVE'
      AND (actor.role='TENANT_OWNER' OR (
        NEW.admission_provenance='NATIVE_COLD_CURRENT'
        AND EXISTS (
          SELECT 1 FROM profile_grants AS acl
          WHERE acl.tenant_id=actor.tenant_id
            AND acl.profile_id=profile.profile_id
            AND acl.actor_id=actor.actor_id
            AND acl.role='PROFILE_OPERATOR'
        )
      ))
      AND binding.status='ACTIVE'
      AND binding.bound_at_ms<=NEW.admitted_at_ms
      AND current_grant.status='ACTIVE'
      AND current_grant.revoked_at_ms IS NULL
      AND current_grant.authorized_at_ms<=NEW.admitted_at_ms
      AND old_grant.status='ACTIVE'
      AND old_grant.revoked_at_ms IS NULL
      AND old_grant.authorized_at_ms<=NEW.admitted_at_ms
      AND (
        (NEW.admission_provenance='NATIVE_COLD_CURRENT'
         AND EXISTS (
           SELECT 1 FROM profile_generation_successor_commands AS successor
           WHERE successor.tenant_id=profile.tenant_id
             AND successor.profile_id=profile.profile_id
             AND successor.generation_id=current.generation_id
             AND successor.base_generation_id=old.generation_id
         ))
        OR NEW.admission_provenance='STAGING_LEGACY_NO_NATIVE_RESTORE'
      )
      AND NOT EXISTS (
        SELECT 1 FROM device_authorizations AS other
        WHERE other.tenant_id=profile.tenant_id
          AND other.profile_id=profile.profile_id
          AND other.generation_id=old.generation_id
          AND other.status='ACTIVE'
          AND other.device_id<>NEW.admitted_by_device_id
      )
      AND NOT EXISTS (
        SELECT 1 FROM device_jobs AS job
        WHERE job.tenant_id=profile.tenant_id
          AND job.profile_id=profile.profile_id
          AND job.generation_id=old.generation_id
          AND job.status NOT IN ('SUCCEEDED','FAILED','CANCELLED')
      )
      AND NOT EXISTS (
        SELECT 1 FROM profile_generation_working_proofs AS proof
        WHERE proof.tenant_id=profile.tenant_id
          AND proof.profile_id=profile.profile_id
          AND proof.generation_id=old.generation_id
          AND NEW.admission_provenance='STAGING_LEGACY_NO_NATIVE_RESTORE'
      )
      AND NOT EXISTS (
        SELECT 1 FROM profile_coordinator_projections AS coordinator
        WHERE coordinator.tenant_id=profile.tenant_id
          AND coordinator.profile_id=profile.profile_id
          AND (coordinator.coordinator_status<>'idle'
            OR coordinator.pending_launch_intent_id IS NOT NULL)
      )
      AND NOT EXISTS (
        SELECT 1 FROM profile_delete_commands AS deleting
        WHERE deleting.tenant_id=profile.tenant_id
          AND deleting.profile_id=profile.profile_id
      )
      AND NEW.not_before_at_ms>=COALESCE((
        SELECT MAX(issued.expires_at_ms)
        FROM profile_generation_upload_reservations AS issued
        WHERE issued.tenant_id=profile.tenant_id
          AND issued.profile_id=profile.profile_id
          AND issued.generation_id=old.generation_id
      ),0)
  );
END;

-- Preserve immutable admission identity for BOTH modes when the minute
-- executor records terminal absence. 0042's proof and descriptor fields
-- remain immutable; only deleted_at_ms can move NULL -> exact final receipt.
DROP TRIGGER profile_generation_retirement_append_only_update;
CREATE TRIGGER profile_generation_retirement_append_only_update
BEFORE UPDATE ON profile_generation_retirement_intents
FOR EACH ROW WHEN NOT (
    OLD.deleted_at_ms IS NULL
    AND NEW.deleted_at_ms IS NOT NULL
    AND NEW.deleted_at_ms >= OLD.not_before_at_ms
    AND NEW.tenant_id=OLD.tenant_id
    AND NEW.profile_id=OLD.profile_id
    AND NEW.generation_id=OLD.generation_id
    AND NEW.observed_current_generation_id=OLD.observed_current_generation_id
    AND NEW.expected_profile_version=OLD.expected_profile_version
    AND NEW.object_key=OLD.object_key
    AND NEW.metadata_digest=OLD.metadata_digest
    AND NEW.container_digest=OLD.container_digest
    AND NEW.current_object_key=OLD.current_object_key
    AND NEW.current_metadata_digest=OLD.current_metadata_digest
    AND NEW.current_container_digest=OLD.current_container_digest
    AND NEW.sealed_current_native_sha256=OLD.sealed_current_native_sha256
    AND NEW.restored_current_native_sha256=OLD.restored_current_native_sha256
    AND NEW.admission_provenance=OLD.admission_provenance
    AND NEW.admitted_by_actor_id=OLD.admitted_by_actor_id
    AND NEW.admitted_by_device_id=OLD.admitted_by_device_id
    AND NEW.admitted_at_ms=OLD.admitted_at_ms
    AND NEW.not_before_at_ms=OLD.not_before_at_ms
)
BEGIN SELECT RAISE(ABORT,'current_retirement_append_only'); END;
