use crate::d1_governed_commands::D1GovernedCommandRepository;
use crate::d1_idempotency::{D1IdempotencyRepository, IdempotencyDecision};
use crate::d1_identity_acl::{
    CreateProfileMutation, MutationEnvelope, ProfileAssignmentMutation, ProfileGrantMutation,
    ProfileGrantValue, ProfileRenameMutation, ResolvedMembershipRole,
};
use crate::d1_identity_queries::{
    D1IdentityQueryRepository, ProfileProjection, ProfileProjectionQueryError,
};
use application_ports::CommandExecutionEvidence;
use application_ports::profile_creation::ProfileCreateGrantSpec;
use application_ports::profiles::{
    ProfileApplicationPort, ProfileAssignmentApplicationPort, ProfileAssignmentPortError,
    ProfileAssignmentPortErrorClass, ProfileAssignmentWrite, ProfileCreateWrite,
    ProfileDetachmentWrite, ProfileGrantApplicationPort, ProfileGrantPortError,
    ProfileGrantPortErrorClass, ProfileGrantRole, ProfileGrantWrite, ProfilePortError,
    ProfilePortErrorClass, ProfileReadModel, ProfileRenameWrite, ProfileReplayDecision,
    ProfileReplayReceipt, ProfileStatus,
};
use identity_access_domain::MembershipRole;
use profile_platform_primitives::{
    ActorContext, ActorId, AggregateVersion, ProfileId, TenantScope,
};
use worker::Error;
use worker::d1::D1Database;

pub struct D1ProfileApplicationRepository {
    governed: D1GovernedCommandRepository,
    idempotency: D1IdempotencyRepository,
    queries: D1IdentityQueryRepository,
}

impl D1ProfileApplicationRepository {
    #[must_use]
    pub const fn new(
        governed_database: D1Database,
        idempotency_database: D1Database,
        query_database: D1Database,
    ) -> Self {
        Self {
            governed: D1GovernedCommandRepository::new(governed_database),
            idempotency: D1IdempotencyRepository::new(idempotency_database),
            queries: D1IdentityQueryRepository::new(query_database),
        }
    }
}

impl ProfileApplicationPort for D1ProfileApplicationRepository {
    async fn decide_replay(
        &self,
        actor: &ActorContext,
        command_name: &str,
        evidence: &CommandExecutionEvidence,
    ) -> Result<ProfileReplayDecision, ProfilePortError> {
        self.idempotency
            .decide(
                actor.tenant_scope(),
                actor.actor_id(),
                evidence.idempotency_key(),
                command_name,
                evidence.payload_fingerprint(),
                evidence.now(),
            )
            .await
            .map(map_replay_decision)
            .map_err(map_dependency_error)
    }

    async fn create_profile(
        &self,
        actor: &ActorContext,
        write: &ProfileCreateWrite,
    ) -> Result<(), ProfilePortError> {
        let evidence = write.evidence();
        let mutation = CreateProfileMutation {
            profile_id: write.profile().profile_id(),
            display_name: write.display_name().as_str(),
            envelope: mutation_envelope(evidence, write.event_payload_json()),
        };
        let persisted = match write.assignment() {
            Some(assignment) => {
                self.governed
                    .create_and_attach_profile(
                        actor,
                        mutation,
                        assignment,
                        map_profile_grant_role(write.creator_grant_role()),
                        write.creator_grant_reason(),
                    )
                    .await
            }
            None => {
                self.governed
                    .create_profile(
                        actor,
                        mutation,
                        map_profile_grant_role(write.creator_grant_role()),
                        write.creator_grant_reason(),
                    )
                    .await
            }
        };
        persisted.map(|_| ()).map_err(map_write_error)
    }

    async fn rename_profile(
        &self,
        actor: &ActorContext,
        write: &ProfileRenameWrite,
    ) -> Result<(), ProfilePortError> {
        let mutation = ProfileRenameMutation {
            profile_id: write.profile_id(),
            display_name: write.display_name().as_str(),
            expected_metadata_version: write.expected_metadata_version(),
            envelope: mutation_envelope(write.evidence(), write.event_payload_json()),
        };
        self.governed
            .rename_profile(actor, mutation)
            .await
            .map(|_| ())
            .map_err(map_write_error)
    }

    async fn find_visible_profile(
        &self,
        scope: &TenantScope,
        actor_id: &ActorId,
        role: MembershipRole,
        profile_id: &ProfileId,
    ) -> Result<Option<ProfileReadModel>, ProfilePortError> {
        self.queries
            .find_visible_profile(scope, actor_id, resolved_role(role), profile_id)
            .await
            .map_err(map_profile_query_error)?
            .map(profile_read_model)
            .transpose()
    }
}

impl ProfileAssignmentApplicationPort for D1ProfileApplicationRepository {
    async fn decide_assignment_replay(
        &self,
        actor: &ActorContext,
        command_name: &str,
        evidence: &CommandExecutionEvidence,
    ) -> Result<ProfileReplayDecision, ProfileAssignmentPortError> {
        self.idempotency
            .decide(
                actor.tenant_scope(),
                actor.actor_id(),
                evidence.idempotency_key(),
                command_name,
                evidence.payload_fingerprint(),
                evidence.now(),
            )
            .await
            .map(map_replay_decision)
            .map_err(map_assignment_dependency_error)
    }

    async fn assign_profile(
        &self,
        actor: &ActorContext,
        write: &ProfileAssignmentWrite,
    ) -> Result<(), ProfileAssignmentPortError> {
        let evidence = write.evidence();
        let mutation = ProfileAssignmentMutation {
            assignment_id: write.assignment_id(),
            profile_id: write.profile_id(),
            client_id: write.client_id(),
            expected_metadata_version: write.expected_metadata_version(),
            reason: write.reason(),
            envelope: mutation_envelope(evidence, write.event_payload_json()),
        };
        self.governed
            .assign_profile(actor, mutation)
            .await
            .map(|_| ())
            .map_err(map_assignment_write_error)
    }

    async fn detach_profile(
        &self,
        actor: &ActorContext,
        write: &ProfileDetachmentWrite,
    ) -> Result<(), ProfileAssignmentPortError> {
        let evidence = write.evidence();
        let mutation = ProfileAssignmentMutation {
            assignment_id: write.assignment_id(),
            profile_id: write.profile_id(),
            client_id: write.client_id(),
            expected_metadata_version: write.expected_metadata_version(),
            reason: write.reason(),
            envelope: mutation_envelope(evidence, write.event_payload_json()),
        };
        self.governed
            .detach_profile(actor, mutation)
            .await
            .map(|_| ())
            .map_err(map_assignment_write_error)
    }
}

impl ProfileGrantApplicationPort for D1ProfileApplicationRepository {
    async fn decide_profile_grant_replay(
        &self,
        actor: &ActorContext,
        command_name: &str,
        evidence: &CommandExecutionEvidence,
    ) -> Result<ProfileReplayDecision, ProfileGrantPortError> {
        self.idempotency
            .decide(
                actor.tenant_scope(),
                actor.actor_id(),
                evidence.idempotency_key(),
                command_name,
                evidence.payload_fingerprint(),
                evidence.now(),
            )
            .await
            .map(map_replay_decision)
            .map_err(map_profile_grant_dependency_error)
    }

    async fn grant_profile(
        &self,
        actor: &ActorContext,
        write: &ProfileGrantWrite,
    ) -> Result<(), ProfileGrantPortError> {
        self.write_profile_grant(actor, write, false).await
    }

    async fn revoke_profile_grant(
        &self,
        actor: &ActorContext,
        write: &ProfileGrantWrite,
    ) -> Result<(), ProfileGrantPortError> {
        self.write_profile_grant(actor, write, true).await
    }
}

impl D1ProfileApplicationRepository {
    async fn write_profile_grant(
        &self,
        actor: &ActorContext,
        write: &ProfileGrantWrite,
        revoke: bool,
    ) -> Result<(), ProfileGrantPortError> {
        let evidence = write.evidence();
        let mutation = ProfileGrantMutation {
            target_actor_id: write.target_actor_id(),
            profile_id: write.profile_id(),
            expected_metadata_version: write.expected_metadata_version(),
            role: map_profile_grant_role(write.role()),
            reason: write.reason(),
            envelope: mutation_envelope(evidence, write.event_payload_json()),
        };
        let result = if revoke {
            self.governed.revoke_profile_grant(actor, mutation).await
        } else {
            self.governed.grant_profile(actor, mutation).await
        };
        result.map(|_| ()).map_err(map_profile_grant_write_error)
    }
}

fn mutation_envelope<'a>(
    evidence: &'a CommandExecutionEvidence,
    payload_json: &'a str,
) -> MutationEnvelope<'a> {
    MutationEnvelope {
        idempotency_key: evidence.idempotency_key(),
        payload_fingerprint: evidence.payload_fingerprint(),
        audit_event_id: evidence.audit_event_id(),
        outbox_event_id: evidence.outbox_event_id(),
        payload_json,
        now: evidence.now(),
        idempotency_expires_at: evidence.idempotency_expires_at(),
    }
}

fn map_replay_decision(decision: IdempotencyDecision) -> ProfileReplayDecision {
    match decision {
        IdempotencyDecision::Miss => ProfileReplayDecision::Miss,
        IdempotencyDecision::Replay(receipt) => {
            ProfileReplayDecision::Replay(ProfileReplayReceipt::new(
                receipt.result_code(),
                receipt.result_reference().map(str::to_owned),
            ))
        }
        IdempotencyDecision::Conflict => ProfileReplayDecision::Conflict,
    }
}

const fn resolved_role(role: MembershipRole) -> ResolvedMembershipRole {
    match role {
        MembershipRole::TenantOwner => ResolvedMembershipRole::TenantOwner,
        MembershipRole::Member => ResolvedMembershipRole::Member,
    }
}

const fn map_profile_grant_role(role: ProfileGrantRole) -> ProfileGrantValue {
    match role {
        ProfileGrantRole::Viewer => ProfileGrantValue::Viewer,
        ProfileGrantRole::Operator => ProfileGrantValue::Operator,
    }
}

fn profile_read_model(projection: ProfileProjection) -> Result<ProfileReadModel, ProfilePortError> {
    let status = match projection.status() {
        "DRAFT" => ProfileStatus::Draft,
        "QUARANTINED" => ProfileStatus::Quarantined,
        "READY" => ProfileStatus::Ready,
        "IN_USE" => ProfileStatus::InUse,
        "DIRTY_LOCAL" => ProfileStatus::DirtyLocal,
        "SYNCING" => ProfileStatus::Syncing,
        "SUSPENDED" => ProfileStatus::Suspended,
        "DELETING" => ProfileStatus::Deleting,
        "DELETED" => ProfileStatus::Deleted,
        _ => return Err(integrity_failure()),
    };
    let version = AggregateVersion::new(projection.version()).map_err(|_| integrity_failure())?;
    let metadata_version =
        AggregateVersion::new(projection.metadata_version()).map_err(|_| integrity_failure())?;
    Ok(ProfileReadModel::new(
        projection.profile_id().clone(),
        status,
        version,
        metadata_version,
        projection.active_generation_id().cloned(),
        projection.linked_client_id().cloned(),
        projection.display_name().to_owned(),
    ))
}

fn map_write_error(error: Error) -> ProfilePortError {
    ProfilePortError::new(classify_write_failure(&error.to_string()))
}

fn map_dependency_error(_error: Error) -> ProfilePortError {
    ProfilePortError::new(ProfilePortErrorClass::DependencyUnavailable)
}

const fn map_profile_query_error(error: ProfileProjectionQueryError) -> ProfilePortError {
    ProfilePortError::new(match error {
        ProfileProjectionQueryError::DependencyUnavailable => {
            ProfilePortErrorClass::DependencyUnavailable
        }
        ProfileProjectionQueryError::IntegrityFailure => ProfilePortErrorClass::IntegrityFailure,
    })
}

const fn integrity_failure() -> ProfilePortError {
    ProfilePortError::new(ProfilePortErrorClass::IntegrityFailure)
}

fn classify_write_failure(message: &str) -> ProfilePortErrorClass {
    if message.contains("profile_rename_version_mismatch") {
        return ProfilePortErrorClass::VersionConflict;
    }
    if message.contains("profile_create_membership_not_active")
        || message.contains("profile_grant_membership_not_active")
        || message.contains("profile_assignment_owner_required")
        || message.contains("profile_assignment_client_not_active")
    {
        return ProfilePortErrorClass::Conflict;
    }
    if message.contains("UNIQUE constraint failed") {
        return ProfilePortErrorClass::Conflict;
    }
    if message.contains("CHECK constraint failed")
        || message.contains("FOREIGN KEY constraint failed")
        || message.contains("not_governed")
    {
        return ProfilePortErrorClass::IntegrityFailure;
    }
    if message.contains("aggregate version overflow")
        || message.contains("value exceeds SQLite INTEGER")
        || message.contains("idempotency expiry overflow")
    {
        return ProfilePortErrorClass::InternalFailure;
    }
    ProfilePortErrorClass::DependencyUnavailable
}

fn map_assignment_write_error(error: Error) -> ProfileAssignmentPortError {
    ProfileAssignmentPortError::new(classify_assignment_write_failure(&error.to_string()))
}

fn map_assignment_dependency_error(_error: Error) -> ProfileAssignmentPortError {
    ProfileAssignmentPortError::new(ProfileAssignmentPortErrorClass::DependencyUnavailable)
}

fn classify_assignment_write_failure(message: &str) -> ProfileAssignmentPortErrorClass {
    if message.contains("owner_required")
        || message.contains("profile_missing")
        || message.contains("client_missing")
        || message.contains("client_not_active")
        || message.contains("target_missing")
    {
        return ProfileAssignmentPortErrorClass::NotFound;
    }
    if message.contains("state_mismatch")
        || message.contains("version_mismatch")
        || message.contains("tenant_version_mismatch")
    {
        return ProfileAssignmentPortErrorClass::VersionConflict;
    }
    if message.contains("time_regression")
        || message.contains("invalid_transition")
        || message.contains("grant_missing")
        || message.contains("active_assignment_missing")
    {
        return ProfileAssignmentPortErrorClass::InvalidState;
    }
    if message.contains("UNIQUE constraint failed") {
        return ProfileAssignmentPortErrorClass::Conflict;
    }
    if message.contains("CHECK constraint failed")
        || message.contains("FOREIGN KEY constraint failed")
        || message.contains("not_governed")
    {
        return ProfileAssignmentPortErrorClass::IntegrityFailure;
    }
    if message.contains("aggregate version overflow")
        || message.contains("value exceeds SQLite INTEGER")
        || message.contains("idempotency expiry overflow")
    {
        return ProfileAssignmentPortErrorClass::InternalFailure;
    }
    ProfileAssignmentPortErrorClass::DependencyUnavailable
}

fn map_profile_grant_write_error(error: Error) -> ProfileGrantPortError {
    ProfileGrantPortError::new(classify_profile_grant_write_failure(&error.to_string()))
}

fn map_profile_grant_dependency_error(_error: Error) -> ProfileGrantPortError {
    ProfileGrantPortError::new(ProfileGrantPortErrorClass::DependencyUnavailable)
}

fn classify_profile_grant_write_failure(message: &str) -> ProfileGrantPortErrorClass {
    if message.contains("owner_required")
        || message.contains("profile_missing")
        || message.contains("target_missing")
        || message.contains("target_not_active_member")
    {
        return ProfileGrantPortErrorClass::NotFound;
    }
    if message.contains("state_mismatch")
        || message.contains("version_mismatch")
        || message.contains("tenant_version_mismatch")
    {
        return ProfileGrantPortErrorClass::VersionConflict;
    }
    if message.contains("time_regression")
        || message.contains("invalid_transition")
        || message.contains("grant_missing")
    {
        return ProfileGrantPortErrorClass::InvalidState;
    }
    if message.contains("UNIQUE constraint failed") {
        return ProfileGrantPortErrorClass::Conflict;
    }
    if message.contains("CHECK constraint failed")
        || message.contains("FOREIGN KEY constraint failed")
        || message.contains("not_governed")
    {
        return ProfileGrantPortErrorClass::IntegrityFailure;
    }
    if message.contains("aggregate version overflow")
        || message.contains("value exceeds SQLite INTEGER")
        || message.contains("idempotency expiry overflow")
    {
        return ProfileGrantPortErrorClass::InternalFailure;
    }
    ProfileGrantPortErrorClass::DependencyUnavailable
}

#[cfg(test)]
mod tests {
    use super::{
        classify_assignment_write_failure, classify_profile_grant_write_failure,
        classify_write_failure, map_profile_query_error,
    };
    use crate::d1_identity_queries::ProfileProjectionQueryError;
    use application_ports::profiles::{
        ProfileAssignmentPortErrorClass, ProfileGrantPortErrorClass, ProfilePortErrorClass,
    };

    #[test]
    fn profile_write_failures_keep_public_classes_stable() {
        assert_eq!(
            classify_write_failure(
                "UNIQUE constraint failed: profile_create_commands.tenant_id, profile_create_commands.command_id"
            ),
            ProfilePortErrorClass::Conflict
        );
        assert_eq!(
            classify_write_failure("profile_create_membership_not_active"),
            ProfilePortErrorClass::Conflict
        );
        assert_eq!(
            classify_write_failure("profile_grant_membership_not_active"),
            ProfilePortErrorClass::Conflict
        );
        assert_eq!(
            classify_write_failure("profile_assignment_client_not_active"),
            ProfilePortErrorClass::Conflict
        );
        assert_eq!(
            classify_write_failure("profile_assignment_owner_required"),
            ProfilePortErrorClass::Conflict
        );
        assert_eq!(
            classify_write_failure("CHECK constraint failed: browser_profiles"),
            ProfilePortErrorClass::IntegrityFailure
        );
        assert_eq!(
            classify_write_failure("value exceeds SQLite INTEGER"),
            ProfilePortErrorClass::InternalFailure
        );
        assert_eq!(
            classify_write_failure("network request failed"),
            ProfilePortErrorClass::DependencyUnavailable
        );
    }

    #[test]
    fn malformed_d1_profile_is_integrity_not_dependency() {
        assert_eq!(
            map_profile_query_error(ProfileProjectionQueryError::IntegrityFailure).class(),
            ProfilePortErrorClass::IntegrityFailure
        );
        assert_eq!(
            map_profile_query_error(ProfileProjectionQueryError::DependencyUnavailable).class(),
            ProfilePortErrorClass::DependencyUnavailable
        );
    }

    #[test]
    fn assignment_write_failures_keep_legacy_public_classes() {
        assert_eq!(
            classify_assignment_write_failure("profile_assignment_profile_missing"),
            ProfileAssignmentPortErrorClass::NotFound
        );
        assert_eq!(
            classify_assignment_write_failure("profile_assignment_client_not_active"),
            ProfileAssignmentPortErrorClass::NotFound
        );
        assert_eq!(
            classify_assignment_write_failure("profile_assignment_profile_version_mismatch"),
            ProfileAssignmentPortErrorClass::VersionConflict
        );
        assert_eq!(
            classify_assignment_write_failure("profile_assignment_active_assignment_missing"),
            ProfileAssignmentPortErrorClass::InvalidState
        );
        assert_eq!(
            classify_assignment_write_failure(
                "UNIQUE constraint failed: profile_assignment_commands.tenant_id"
            ),
            ProfileAssignmentPortErrorClass::Conflict
        );
        assert_eq!(
            classify_assignment_write_failure("profile_assignment_not_governed"),
            ProfileAssignmentPortErrorClass::IntegrityFailure
        );
        assert_eq!(
            classify_assignment_write_failure("aggregate version overflow"),
            ProfileAssignmentPortErrorClass::InternalFailure
        );
        assert_eq!(
            classify_assignment_write_failure("network request failed"),
            ProfileAssignmentPortErrorClass::DependencyUnavailable
        );
    }

    #[test]
    fn profile_grant_write_failures_keep_legacy_public_classes() {
        assert_eq!(
            classify_profile_grant_write_failure("profile_grant_profile_missing"),
            ProfileGrantPortErrorClass::NotFound
        );
        assert_eq!(
            classify_profile_grant_write_failure("profile_grant_target_not_active_member"),
            ProfileGrantPortErrorClass::NotFound
        );
        assert_eq!(
            classify_profile_grant_write_failure("profile_grant_profile_version_mismatch"),
            ProfileGrantPortErrorClass::VersionConflict
        );
        assert_eq!(
            classify_profile_grant_write_failure("profile_grant_missing"),
            ProfileGrantPortErrorClass::InvalidState
        );
        assert_eq!(
            classify_profile_grant_write_failure(
                "UNIQUE constraint failed: profile_grant_commands.tenant_id"
            ),
            ProfileGrantPortErrorClass::Conflict
        );
        assert_eq!(
            classify_profile_grant_write_failure("profile_grant_not_governed"),
            ProfileGrantPortErrorClass::IntegrityFailure
        );
        assert_eq!(
            classify_profile_grant_write_failure("aggregate version overflow"),
            ProfileGrantPortErrorClass::InternalFailure
        );
        assert_eq!(
            classify_profile_grant_write_failure("network request failed"),
            ProfileGrantPortErrorClass::DependencyUnavailable
        );
    }
}
