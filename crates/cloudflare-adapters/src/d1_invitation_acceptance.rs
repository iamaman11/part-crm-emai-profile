use crate::access_identity::VerifiedExternalIdentity;
use crate::d1_identity_acl::{MutationEnvelope, VerifiedBootstrapContext};
use profile_platform_primitives::{CorrelationId, IdentityId, InvitationId, TenantScope};
use worker::d1::{D1Database, D1Result};
use worker::{Error, Result, query};

const IDENTITY_CREATE: &str = r#"
INSERT INTO identities (
    identity_id, access_subject, verified_contact_hint, created_at_ms
) VALUES (?, ?, ?, ?)
ON CONFLICT(access_subject) DO NOTHING
"#;

const MEMBERSHIP_CREATE: &str = r#"
INSERT INTO memberships (
    tenant_id, actor_id, identity_id, role, status, version,
    created_at_ms, updated_at_ms
) VALUES (?, ?, (SELECT identity_id FROM identities WHERE access_subject=?), 'MEMBER', 'ACTIVE', 1, ?, ?)
"#;

const ACCEPTANCE_CREATE: &str = r#"
INSERT INTO invitation_acceptances (
    tenant_id, invitation_id, identity_id, actor_id, accepted_at_ms
) VALUES (?, ?, (SELECT identity_id FROM identities WHERE access_subject=?), ?, ?)
"#;

const MATCH_INVITATION_CONTACT: &str = r#"
SELECT 1 AS contact_matches FROM invitations
WHERE tenant_id=? AND invitation_id=?
  AND invited_contact_hmac IN (SELECT value FROM json_each(?))
"#;

const IDEMPOTENCY_CREATE: &str = r#"
INSERT INTO idempotency_records (
    tenant_id, actor_id, idempotency_key, command_name, payload_fingerprint,
    result_code, result_reference, created_at_ms, expires_at_ms
) VALUES (?, ?, ?, 'invitation.accept', ?, 'accepted', ?, ?, ?)
"#;

const AUDIT_CREATE: &str = r#"
INSERT INTO audit_events (
    tenant_id, audit_event_id, correlation_id, actor_id, action,
    resource_type, resource_id, result_code, occurred_at_ms
) VALUES (?, ?, ?, ?, 'invitation.accept', 'invitation', ?, 'accepted', ?)
"#;

const OUTBOX_CREATE: &str = r#"
INSERT INTO outbox_events (
    tenant_id, outbox_event_id, aggregate_type, aggregate_id,
    aggregate_version, event_type, payload_json, created_at_ms
) VALUES (?, ?, 'membership', ?, 1, 'membership.activated.v1', ?, ?)
"#;

pub struct AcceptInvitationMutation<'a> {
    pub invitation_id: &'a InvitationId,
    pub identity_id: &'a IdentityId,
    pub envelope: MutationEnvelope<'a>,
}

pub struct D1InvitationAcceptanceRepository {
    database: D1Database,
}

impl D1InvitationAcceptanceRepository {
    #[must_use]
    pub const fn new(database: D1Database) -> Self {
        Self { database }
    }

    pub async fn matches_contact(
        &self,
        scope: &TenantScope,
        invitation: &InvitationId,
        proofs: &[String],
    ) -> Result<bool> {
        if proofs.is_empty() {
            return Ok(false);
        }
        let proofs_json = serde_json::to_string(proofs)?;
        Ok(query!(
            &self.database,
            MATCH_INVITATION_CONTACT,
            scope.tenant_id().as_str(),
            invitation.as_str(),
            proofs_json.as_str()
        )?
        .first::<i32>(Some("contact_matches"))
        .await?
        .is_some())
    }

    pub async fn accept(
        &self,
        context: &VerifiedBootstrapContext,
        identity: &VerifiedExternalIdentity,
        correlation_id: &CorrelationId,
        mutation: AcceptInvitationMutation<'_>,
    ) -> Result<Vec<D1Result>> {
        let tenant_id = context.scope().tenant_id().as_str();
        let actor_id = context.actor_id().as_str();
        let now = sqlite_integer(mutation.envelope.now.value())?;
        let expires_at = sqlite_integer(mutation.envelope.idempotency_expires_at.value())?;
        let statements = vec![
            query!(
                &self.database,
                IDENTITY_CREATE,
                mutation.identity_id.as_str(),
                identity.subject(),
                identity.contact_hint(),
                now
            )?,
            query!(
                &self.database,
                MEMBERSHIP_CREATE,
                tenant_id,
                actor_id,
                identity.subject(),
                now,
                now
            )?,
            query!(
                &self.database,
                ACCEPTANCE_CREATE,
                tenant_id,
                mutation.invitation_id.as_str(),
                identity.subject(),
                actor_id,
                now
            )?,
            query!(
                &self.database,
                IDEMPOTENCY_CREATE,
                tenant_id,
                actor_id,
                mutation.envelope.idempotency_key.as_str(),
                mutation.envelope.payload_fingerprint.as_str(),
                actor_id,
                now,
                expires_at
            )?,
            query!(
                &self.database,
                AUDIT_CREATE,
                tenant_id,
                mutation.envelope.audit_event_id.as_str(),
                correlation_id.as_str(),
                actor_id,
                mutation.invitation_id.as_str(),
                now
            )?,
            query!(
                &self.database,
                OUTBOX_CREATE,
                tenant_id,
                mutation.envelope.outbox_event_id.as_str(),
                actor_id,
                mutation.envelope.payload_json,
                now
            )?,
        ];
        self.database.batch(statements).await
    }
}

fn sqlite_integer(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| Error::RustError("value exceeds SQLite INTEGER".to_owned()))
}
