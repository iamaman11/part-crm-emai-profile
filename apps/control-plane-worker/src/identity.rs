use crate::access_session::{
    correlation_hint, membership_role, neutral_not_found, problem, resolve_active_request_actor,
    verify_human_identity, verify_request_identity,
};
use crate::command_evidence;
use crate::composition::{identity_ceremony_application, identity_governance_application};
use application_ports::identity_ceremonies::VerifiedIdentitySnapshot;
use client_domain::{ContactKind, ContactNormalizationVersion, normalize_contact_value};
use control_plane_contract::RouteClass;
use control_plane_contract::public_api::OwnerBootstrapRequest;
use identity_access_domain::lifecycle::InitialOwnerPolicy;
use profile_platform_primitives::{
    ActorContext, ActorId, AggregateVersion, IdentityId, InvitationId, TenantId, TenantScope,
    UnixMillis,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use use_cases_identity::identity_ceremonies::{
    ExecuteInvitationAcceptCommand, ExecuteOwnerBootstrapCommand, IdentityCeremonyOutcome,
    execute_invitation_accept, execute_owner_bootstrap,
};
use use_cases_identity::identity_governance::{
    ExecuteInvitationCreateCommand, ExecuteMembershipStatusCommand, ExecuteOwnerTransferCommand,
    IdentityGovernanceOperationError, IdentityMutationOutcome, authorize_identity_governance,
    execute_invitation_create, execute_membership_status, execute_owner_transfer,
};
use worker::{Date, Env, Error, Request, Response, Result};

const INITIAL_OWNER_EMAIL_VAR: &str = "INITIAL_OWNER_EMAIL";
const INVITATION_MAX_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1000;

fn normalize_invitation_email(email: &str) -> Option<String> {
    normalize_contact_value(ContactKind::Email, ContactNormalizationVersion::V1, email).ok()?;
    let (local, domain) = email.trim().split_once('@')?;
    // Domain names are case-insensitive. Do not equate distinct mailbox local parts.
    Some(format!("{local}@{}", domain.to_ascii_lowercase()))
}

#[cfg(target_arch = "wasm32")]
fn invitation_contact_proofs(
    env: &Env,
    tenant: &TenantId,
    invitation: &InvitationId,
    email: &str,
) -> Result<Vec<String>> {
    crate::composition::client_contact_protection(env)?
        .invitation_contact_proofs(tenant, invitation, email)
        .map_err(|_| Error::RustError("invitation contact verification unavailable".to_owned()))
}

#[cfg(not(target_arch = "wasm32"))]
fn invitation_contact_proofs(
    _env: &Env,
    _tenant: &TenantId,
    _invitation: &InvitationId,
    _email: &str,
) -> Result<Vec<String>> {
    Err(Error::RustError(
        "invitation contact verification unavailable".to_owned(),
    ))
}

pub(crate) fn initial_owner_policy(env: &Env) -> InitialOwnerPolicy {
    let contact = env
        .var(INITIAL_OWNER_EMAIL_VAR)
        .ok()
        .map(|value| value.to_string());
    InitialOwnerPolicy::new(contact.as_deref())
}

fn bootstrap_identifier(kind: &str, values: &[&str]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"part-crm:initial-organization:v1");
    for value in core::iter::once(&kind).chain(values.iter()) {
        hash.update(value.len().to_string().as_bytes());
        hash.update(b":");
        hash.update(value.as_bytes());
    }
    let digest: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{kind}_{digest}")
}

pub(crate) fn initial_organization_scope(env: &Env) -> Result<TenantScope> {
    let issuer = env.var("ACCESS_ISSUER")?.to_string();
    let audience = env.var("ACCESS_AUDIENCE")?.to_string();
    TenantId::parse(bootstrap_identifier("tenant", &[&issuer, &audience]))
        .map(TenantScope::new)
        .map_err(|_| Error::RustError("initial organization identity is invalid".to_owned()))
}

pub async fn dispatch(route: RouteClass, request: &mut Request, env: &Env) -> Result<Response> {
    let path = request.path();
    let segments: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let tenant_id = segments.get(3).copied().unwrap_or_default();

    match route {
        RouteClass::OwnerBootstrapApi => bootstrap_owner(request, env).await,
        RouteClass::OwnerTransferApi => transfer_owner(request, env, tenant_id).await,
        RouteClass::InvitationCollectionApi => create_invitation(request, env, tenant_id).await,
        RouteClass::InvitationAcceptApi => {
            let invitation_id = segments.get(5).copied().unwrap_or_default();
            accept_invitation(request, env, tenant_id, invitation_id).await
        }
        RouteClass::MembershipStatusApi => {
            let actor_id = segments.get(5).copied().unwrap_or_default();
            update_membership_status(request, env, tenant_id, actor_id).await
        }
        _ => neutral_not_found(&correlation_hint(request)),
    }
}

async fn bootstrap_owner(request: &mut Request, env: &Env) -> Result<Response> {
    let Some((identity, correlation)) = verify_human_identity(request, env).await? else {
        return neutral_not_found(&correlation_hint(request));
    };
    let correlation_id = correlation.as_str();
    let policy = initial_owner_policy(env);
    if !policy.allows(identity.contact_hint()) {
        return neutral_not_found(correlation_id);
    }
    let mut body = match request.json::<OwnerBootstrapRequest>().await {
        Ok(value) => value,
        Err(_) => return invalid_request(correlation_id),
    };
    body.tenant_display_name = body.tenant_display_name.trim().to_owned();
    if body.tenant_display_name.is_empty() || body.tenant_display_name.chars().count() > 200 {
        return invalid_request(correlation_id);
    }
    let scope = initial_organization_scope(env)?;
    let actor_id = match ActorId::parse(bootstrap_identifier(
        "actor",
        &[scope.tenant_id().as_str(), identity.subject()],
    )) {
        Ok(value) => value,
        Err(_) => return invalid_request(correlation_id),
    };
    let identity_id = match IdentityId::parse(bootstrap_identifier(
        "identity",
        &[scope.tenant_id().as_str(), identity.subject()],
    )) {
        Ok(value) => value,
        Err(_) => return invalid_request(correlation_id),
    };
    let evidence_actor = ActorContext::new(scope.clone(), actor_id.clone(), correlation.clone());
    let evidence = match command_evidence::from_request(request, &evidence_actor, &body) {
        Ok(value) => value,
        Err(_) => return invalid_request(correlation_id),
    };
    let snapshot = VerifiedIdentitySnapshot::new(
        identity.subject(),
        identity.contact_hint().map(str::to_owned),
    );
    let application = identity_ceremony_application(env, identity)?;
    match execute_owner_bootstrap(
        scope,
        correlation.clone(),
        snapshot,
        &application,
        ExecuteOwnerBootstrapCommand::new(
            actor_id,
            identity_id,
            body.tenant_display_name,
            evidence,
            policy,
        ),
    )
    .await
    {
        Ok(outcome) => ceremony_receipt(&outcome, if outcome.replayed() { 200 } else { 201 }),
        Err(error) => governance_failure(correlation_id, error),
    }
}

async fn transfer_owner(request: &mut Request, env: &Env, tenant_id: &str) -> Result<Response> {
    let Some(actor) = resolve_active_request_actor(request, env, Some(tenant_id)).await? else {
        return neutral_not_found(&correlation_hint(request));
    };
    let role = membership_role(&actor);
    if let Err(error) = authorize_identity_governance(role) {
        return governance_failure(actor.actor().correlation_id().as_str(), error);
    }
    let body = match request.json::<OwnerTransferRequest>().await {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let next_owner_actor_id = match ActorId::parse(body.next_owner_actor_id.clone()) {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let current_owner_version = match AggregateVersion::new(body.current_owner_version) {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let next_owner_version = match AggregateVersion::new(body.next_owner_version) {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let evidence = match command_evidence::from_request(request, actor.actor(), &body) {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let application = identity_governance_application(env)?;
    match execute_owner_transfer(
        actor.actor(),
        role,
        &application,
        ExecuteOwnerTransferCommand::new(
            next_owner_actor_id,
            current_owner_version,
            next_owner_version,
            evidence,
        ),
    )
    .await
    {
        Ok(outcome) => mutation_receipt(&outcome, 200),
        Err(error) => governance_failure(actor.actor().correlation_id().as_str(), error),
    }
}

async fn create_invitation(request: &mut Request, env: &Env, tenant_id: &str) -> Result<Response> {
    let Some(actor) = resolve_active_request_actor(request, env, Some(tenant_id)).await? else {
        return neutral_not_found(&correlation_hint(request));
    };
    let role = membership_role(&actor);
    if let Err(error) = authorize_identity_governance(role) {
        return governance_failure(actor.actor().correlation_id().as_str(), error);
    }
    let body = match request.json::<InvitationCreateRequest>().await {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let invitation_id = match InvitationId::parse(body.invitation_id.clone()) {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let correlation_id = actor.actor().correlation_id().as_str();
    let context = actor.actor();
    let application = identity_governance_application(env)?;
    let managed = body.invited_email.is_some();
    let contact_proof = match (
        body.invited_email.as_deref(),
        body.invited_contact_hmac.as_deref(),
    ) {
        (Some(email), None) => {
            let now = Date::now().as_millis();
            if body.expires_at_ms <= now || body.expires_at_ms > now + INVITATION_MAX_LIFETIME_MS {
                return invalid_request(correlation_id);
            }
            let Some(email) = normalize_invitation_email(email) else {
                return invalid_request(correlation_id);
            };
            let Some(proof) = invitation_contact_proofs(
                env,
                context.tenant_scope().tenant_id(),
                &invitation_id,
                &email,
            )?
            .into_iter()
            .next() else {
                return problem(
                    correlation_id,
                    503,
                    "invitation_proof_unavailable",
                    "Invitation verification unavailable",
                );
            };
            proof
        }
        (None, Some(proof)) => proof.to_owned(),
        _ => return invalid_request(correlation_id),
    };
    let expected_tenant_version = match body.expected_tenant_version {
        Some(value) => match AggregateVersion::new(value) {
            Ok(value) => value,
            Err(_) => return invalid_request(correlation_id),
        },
        None if managed => match application
            .active_tenant_version(context.tenant_scope())
            .await?
        {
            Some(version) => version,
            None => return neutral_not_found(correlation_id),
        },
        None => return invalid_request(correlation_id),
    };
    let evidence = if managed {
        // Persist a fingerprint of a keyed proof, never a plain email digest.
        command_evidence::from_request(
            request,
            context,
            &(
                invitation_id.as_str(),
                &contact_proof,
                body.expires_at_ms,
                body.expected_tenant_version,
            ),
        )
    } else {
        command_evidence::from_request(request, context, &body)
    };
    let evidence = match evidence {
        Ok(value) => value,
        Err(_) => return invalid_request(correlation_id),
    };
    match execute_invitation_create(
        actor.actor(),
        role,
        &application,
        ExecuteInvitationCreateCommand::new(
            invitation_id,
            contact_proof,
            UnixMillis::new(body.expires_at_ms),
            expected_tenant_version,
            evidence,
        ),
    )
    .await
    {
        Ok(outcome) => mutation_receipt(&outcome, if outcome.replayed() { 200 } else { 201 }),
        Err(error) => governance_failure(actor.actor().correlation_id().as_str(), error),
    }
}

async fn accept_invitation(
    request: &mut Request,
    env: &Env,
    tenant_id: &str,
    invitation_id: &str,
) -> Result<Response> {
    let Some(verified) = verify_request_identity(request, env, Some(tenant_id)).await? else {
        return neutral_not_found(&correlation_hint(request));
    };
    let correlation_id = verified.correlation_id().as_str();
    let body = match request.json::<InvitationAcceptRequest>().await {
        Ok(value) => value,
        Err(_) => return invalid_request(correlation_id),
    };
    if body.identity_id.is_some() != body.actor_id.is_some() {
        return invalid_request(correlation_id);
    }
    let invitation_id = match InvitationId::parse(invitation_id) {
        Ok(value) => value,
        Err(_) => return invalid_request(correlation_id),
    };
    let Some(email) = verified
        .identity()
        .contact_hint()
        .and_then(normalize_invitation_email)
    else {
        return neutral_not_found(correlation_id);
    };
    let tenant = verified.scope().tenant_id();
    let proofs = invitation_contact_proofs(env, tenant, &invitation_id, &email)?;
    let binding = [tenant.as_str(), verified.identity().subject()];
    let identity_id = match IdentityId::parse(
        body.identity_id
            .clone()
            .unwrap_or_else(|| bootstrap_identifier("identity", &binding)),
    ) {
        Ok(value) => value,
        Err(_) => return invalid_request(correlation_id),
    };
    let actor_id = match ActorId::parse(
        body.actor_id
            .clone()
            .unwrap_or_else(|| bootstrap_identifier("actor", &binding)),
    ) {
        Ok(value) => value,
        Err(_) => return invalid_request(correlation_id),
    };
    let evidence_actor = ActorContext::new(
        verified.scope().clone(),
        actor_id.clone(),
        verified.correlation_id().clone(),
    );
    let evidence = match command_evidence::from_request(request, &evidence_actor, &body) {
        Ok(value) => value,
        Err(_) => return invalid_request(correlation_id),
    };
    let snapshot = VerifiedIdentitySnapshot::new(
        verified.identity().subject(),
        verified.identity().contact_hint().map(str::to_owned),
    );
    let application = identity_ceremony_application(env, verified.identity().clone())?
        .with_invitation_contact_proofs(proofs);
    match execute_invitation_accept(
        verified.scope().clone(),
        verified.correlation_id().clone(),
        snapshot,
        &application,
        ExecuteInvitationAcceptCommand::new(actor_id, identity_id, invitation_id, evidence),
    )
    .await
    {
        Ok(outcome) => ceremony_receipt(&outcome, 200),
        Err(error) => governance_failure(correlation_id, error),
    }
}

async fn update_membership_status(
    request: &mut Request,
    env: &Env,
    tenant_id: &str,
    target_actor_id: &str,
) -> Result<Response> {
    let Some(actor) = resolve_active_request_actor(request, env, Some(tenant_id)).await? else {
        return neutral_not_found(&correlation_hint(request));
    };
    let role = membership_role(&actor);
    if let Err(error) = authorize_identity_governance(role) {
        return governance_failure(actor.actor().correlation_id().as_str(), error);
    }
    let body = match request.json::<MembershipStatusRequest>().await {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let target_actor_id = match ActorId::parse(target_actor_id) {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let expected_version = match AggregateVersion::new(body.expected_version) {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let evidence = match command_evidence::from_request(request, actor.actor(), &body) {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.actor().correlation_id().as_str()),
    };
    let application = identity_governance_application(env)?;
    match execute_membership_status(
        actor.actor(),
        role,
        &application,
        ExecuteMembershipStatusCommand::new(
            target_actor_id,
            expected_version,
            body.status,
            evidence,
        ),
    )
    .await
    {
        Ok(outcome) => mutation_receipt(&outcome, 200),
        Err(error) => governance_failure(actor.actor().correlation_id().as_str(), error),
    }
}

fn governance_failure(
    correlation_id: &str,
    error: IdentityGovernanceOperationError,
) -> Result<Response> {
    match error {
        IdentityGovernanceOperationError::InvalidRequest => invalid_request(correlation_id),
        IdentityGovernanceOperationError::NotFound => neutral_not_found(correlation_id),
        IdentityGovernanceOperationError::VersionConflict => {
            problem(correlation_id, 409, "version_conflict", "Version Conflict")
        }
        IdentityGovernanceOperationError::InvalidState => {
            problem(correlation_id, 409, "invalid_state", "Invalid State")
        }
        IdentityGovernanceOperationError::Conflict => {
            problem(correlation_id, 409, "conflict", "Conflict")
        }
        IdentityGovernanceOperationError::IntegrityFailure => problem(
            correlation_id,
            500,
            "integrity_failure",
            "Integrity Failure",
        ),
        IdentityGovernanceOperationError::InternalFailure => {
            problem(correlation_id, 500, "internal_failure", "Internal Failure")
        }
        IdentityGovernanceOperationError::DependencyUnavailable => problem(
            correlation_id,
            503,
            "dependency_unavailable",
            "Dependency Unavailable",
        ),
    }
}

fn invalid_request(correlation_id: &str) -> Result<Response> {
    problem(correlation_id, 400, "invalid_request", "Invalid Request")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MutationReceipt<'a> {
    result_code: &'a str,
    resource_id: &'a str,
    aggregate_version: u64,
}

fn mutation_receipt(outcome: &IdentityMutationOutcome, status: u16) -> Result<Response> {
    Response::from_json(&MutationReceipt {
        result_code: outcome.result_code(),
        resource_id: outcome.resource_id(),
        aggregate_version: outcome.aggregate_version().value(),
    })
    .map(|response| response.with_status(status))
}

fn ceremony_receipt(outcome: &IdentityCeremonyOutcome, status: u16) -> Result<Response> {
    Response::from_json(&MutationReceipt {
        result_code: outcome.result_code(),
        resource_id: outcome.resource_id(),
        aggregate_version: outcome.aggregate_version().value(),
    })
    .map(|response| response.with_status(status))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OwnerTransferRequest {
    next_owner_actor_id: String,
    current_owner_version: u64,
    next_owner_version: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InvitationCreateRequest {
    invitation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    invited_contact_hmac: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    invited_email: Option<String>,
    expires_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_tenant_version: Option<u64>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InvitationAcceptRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    identity_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actor_id: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MembershipStatusRequest {
    status: String,
    expected_version: u64,
}

#[cfg(test)]
mod tests {
    use super::{InvitationCreateRequest, MembershipStatusRequest, MutationReceipt};

    #[test]
    fn invitation_contact_normalizes_domain_and_preserves_mailbox_identity() {
        assert_eq!(
            super::normalize_invitation_email(" Person@EXAMPLE.test ").as_deref(),
            Some("Person@example.test")
        );
        assert_ne!(
            super::normalize_invitation_email("Person@example.test"),
            super::normalize_invitation_email("person@example.test")
        );
        assert!(super::normalize_invitation_email("person @example.test").is_none());
    }

    #[test]
    fn setup_identifiers_are_stable_target_bound_and_unambiguous() {
        use super::bootstrap_identifier;
        let target = bootstrap_identifier("tenant", &["issuer", "audience"]);
        assert_eq!(
            target,
            bootstrap_identifier("tenant", &["issuer", "audience"])
        );
        assert_ne!(
            target,
            bootstrap_identifier("tenant", &["issuer", "other-audience"])
        );
        assert_ne!(
            bootstrap_identifier("actor", &[&target, "subject"]),
            bootstrap_identifier("identity", &[&target, "subject"])
        );
        assert_ne!(
            bootstrap_identifier("actor", &["ab", "c"]),
            bootstrap_identifier("actor", &["a", "bc"])
        );
        assert!(profile_platform_primitives::TenantId::parse(target).is_ok());
    }

    #[test]
    fn setup_request_rejects_client_supplied_identity_or_tenant_fields() {
        use control_plane_contract::public_api::OwnerBootstrapRequest;
        assert!(
            serde_json::from_str::<OwnerBootstrapRequest>(
                r#"{"tenantDisplayName":"Organization"}"#
            )
            .is_ok()
        );
        for field in ["tenantId", "actorId", "identityId", "email", "role"] {
            let value =
                format!(r#"{{"tenantDisplayName":"Organization","{field}":"caller-controlled"}}"#);
            assert!(serde_json::from_str::<OwnerBootstrapRequest>(&value).is_err());
        }
    }

    #[test]
    fn transport_models_are_strict_and_reject_legacy_request_digest()
    -> Result<(), Box<dyn std::error::Error>> {
        let receipt = serde_json::to_value(MutationReceipt {
            result_code: "updated",
            resource_id: "actor_01JIDENTITYTRANSPORT",
            aggregate_version: 2,
        })?;
        assert!(receipt.get("resultCode").is_some());
        assert!(receipt.get("resourceId").is_some());
        assert!(receipt.get("aggregateVersion").is_some());

        let invitation = r#"{
            "invitationId":"invitation_01JIDENTITYTRANSPORT",
            "invitedContactHmac":"contact-hmac",
            "expiresAtMs":100,
            "expectedTenantVersion":1
        }"#;
        assert!(serde_json::from_str::<InvitationCreateRequest>(invitation).is_ok());
        let invitation_with_digest = r#"{
            "invitationId":"invitation_01JIDENTITYTRANSPORT",
            "invitedContactHmac":"contact-hmac",
            "expiresAtMs":100,
            "expectedTenantVersion":1,
            "requestDigest":"legacy"
        }"#;
        assert!(serde_json::from_str::<InvitationCreateRequest>(invitation_with_digest).is_err());

        let membership = r#"{"status":"SUSPENDED","expectedVersion":1}"#;
        assert!(serde_json::from_str::<MembershipStatusRequest>(membership).is_ok());
        let membership_unknown =
            r#"{"status":"SUSPENDED","expectedVersion":1,"legacyIgnoredField":true}"#;
        assert!(serde_json::from_str::<MembershipStatusRequest>(membership_unknown).is_err());
        Ok(())
    }
}
