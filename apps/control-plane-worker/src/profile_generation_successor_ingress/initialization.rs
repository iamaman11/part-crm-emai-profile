use super::*;
use application_ports::generation_initialization::InitialGenerationWrite;
use control_plane_contract::generation_initialization_api::{
    InitialGenerationCommitted, InitialGenerationPrepared, InitialGenerationRequest,
    InitialGenerationWriter,
};
use identity_access_domain::MembershipRole;
use application_ports::identity::ActiveMembershipPort;
use cloudflare_adapters::d1_active_membership::D1ActiveMembership;
use cloudflare_adapters::profile_generation_successor_runtime::ProfileGenerationWriterAuthorityInternalRequest;
use control_plane_contract::{D1_CATALOG_BINDING, PROFILE_COORDINATOR_BINDING};
use profile_platform_primitives::AggregateVersion;
use serde::{Deserialize, Serialize};
use session_domain::coordinator::coordinator_object_name;
use sha2::{Digest, Sha256};
use worker::wasm_bindgen::JsValue;
use worker::{Headers, RequestInit};
use use_cases::generation_initialization::{
    authorize_initial_generation, authorize_initial_generation_access,
    execute_initialize_generation, validate_initial_generation_object,
};
use use_cases::generations::GenerationOperationError;

pub(crate) const INITIAL_COMMIT_PATH: &str = "/profile-initial-generation-commit";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InitialCommitInternalRequest {
    authority: ProfileGenerationWriterAuthorityInternalRequest,
    command: InitialGenerationRequest,
}

impl InitialCommitInternalRequest {
    pub(crate) fn into_domain(
        self,
    ) -> core::result::Result<
        (ActorContext, ProfileGenerationWriterAuthorityRequest, InitialGenerationRequest),
        GenerationOperationError,
    > {
        let (actor, authority) = self
            .authority
            .into_domain()
            .map_err(|_| GenerationOperationError::IntegrityFailure)?;
        let InitialGenerationRequest::Commit { writer, .. } = &self.command else {
            return Err(GenerationOperationError::InvalidRequest);
        };
        if writer.session_id != authority.session_id().as_str()
            || writer.epoch != authority.epoch()
            || writer.fencing_token != authority.fencing_token().as_str()
        {
            return Err(GenerationOperationError::IntegrityFailure);
        }
        Ok((actor, authority, self.command))
    }
}

pub(crate) fn commit_authority_digest(
    actor: &ActorContext,
    authority: &ProfileGenerationWriterAuthorityRequest,
    command: &InitialGenerationRequest,
) -> Result<String> {
    let identity = serde_json::to_vec(&(
        "profile-initial-generation-commit-v1",
        actor.tenant_scope().tenant_id().as_str(),
        actor.actor_id().as_str(),
        authority.device_id().as_str(),
        authority.profile_id().as_str(),
        command,
    ))
    .map_err(|error| worker::Error::RustError(error.to_string()))?;
    Ok(Sha256::digest(identity)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn writer_authority(
    profile_id: &ProfileId,
    device_id: &DeviceId,
    writer: &InitialGenerationWriter,
) -> core::result::Result<ProfileGenerationWriterAuthorityRequest, ()> {
    if writer.epoch == 0 {
        return Err(());
    }
    Ok(ProfileGenerationWriterAuthorityRequest::new(
        device_id.clone(),
        profile_id.clone(),
        SessionId::parse(&writer.session_id).map_err(|_| ())?,
        FencingToken::parse(&writer.fencing_token).map_err(|_| ())?,
        writer.epoch,
    ))
}

async fn forward_initial_commit(
    env: &Env,
    actor: &ActorContext,
    authority: &ProfileGenerationWriterAuthorityRequest,
    command: InitialGenerationRequest,
) -> Result<Response> {
    let payload = serde_json::to_string(&InitialCommitInternalRequest {
        authority: ProfileGenerationWriterAuthorityInternalRequest::from_domain(actor, authority),
        command,
    })
    .map_err(|error| worker::Error::RustError(error.to_string()))?;
    let headers = Headers::new();
    headers.set("content-type", "application/json")?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_body(Some(JsValue::from_str(&payload)));
    let request = Request::new_with_init(
        &format!("https://profile-coordinator.internal{INITIAL_COMMIT_PATH}"),
        &init,
    )?;
    let namespace = env.durable_object(PROFILE_COORDINATOR_BINDING)?;
    let id = namespace.id_from_name(&coordinator_object_name(authority.profile_id()))?;
    let stub = id.get_stub()?;
    stub.fetch_with_request(request).await
}

/// Runs only inside the existing Coordinator's reserved commit boundary.
/// Lease renewal/release/turnover cannot race this exact D1 initialization.
pub(crate) async fn execute_fenced_initial_commit(
    env: &Env,
    request: &Request,
    actor: &ActorContext,
    authority: &ProfileGenerationWriterAuthorityRequest,
    command: &InitialGenerationRequest,
) -> core::result::Result<InitialGenerationCommitted, GenerationOperationError> {
    let InitialGenerationRequest::Commit {
        generation_id,
        expected_profile_version,
        metadata_digest,
        container_digest,
        container_bytes,
        ..
    } = command
    else {
        return Err(GenerationOperationError::InvalidRequest);
    };
    let generation = GenerationId::parse(generation_id)
        .map_err(|_| GenerationOperationError::InvalidRequest)?;
    let version = AggregateVersion::new(*expected_profile_version)
        .map_err(|_| GenerationOperationError::InvalidRequest)?;
    let memberships = D1ActiveMembership::new(
        env.d1(D1_CATALOG_BINDING)
            .map_err(|_| GenerationOperationError::DependencyUnavailable)?,
    );
    let role = memberships
        .active_membership_role(actor.tenant_scope(), actor.actor_id())
        .await
        .map_err(|_| GenerationOperationError::DependencyUnavailable)?
        .ok_or(GenerationOperationError::NotFound)?;
    let application = crate::composition::profile_generation_application(env)
        .map_err(|_| GenerationOperationError::DependencyUnavailable)?;
    let verifier = generation_object_verifier(env)
        .map_err(|_| GenerationOperationError::DependencyUnavailable)?;
    let object = GenerationObjectDescriptor::new(
        authority.profile_id().clone(),
        generation.clone(),
        canonical_generation_object_key(
            actor.tenant_scope().tenant_id(),
            authority.profile_id(),
            &generation,
        ),
        metadata_digest,
        container_digest,
        *container_bytes,
    );
    // The logical commit fingerprint excludes lease credentials: recovery of
    // the same exact object under fresh ownership is not a new generation.
    let identity = (
        generation_id,
        expected_profile_version,
        metadata_digest,
        container_digest,
        container_bytes,
    );
    let evidence = crate::command_evidence::from_profile_initialization(
        request, actor, &generation, &identity, false,
    )
    .map_err(|_| GenerationOperationError::IntegrityFailure)?;
    let outcome = execute_initialize_generation(
        actor,
        role,
        &application,
        &verifier,
        InitialGenerationWrite {
            device_id: authority.device_id().clone(),
            object,
            expected_profile_version: version,
            evidence,
        },
    )
    .await?;
    Ok(InitialGenerationCommitted {
        generation_id: outcome.generation_id.as_str().to_owned(),
        profile_version: outcome.profile_version.value(),
        replayed: outcome.replayed,
    })
}

pub(super) async fn dispatch(
    request: &mut Request,
    env: &Env,
    profile_id: &ProfileId,
    actor: &ActorContext,
    device_id: &DeviceId,
    role: MembershipRole,
) -> Result<Response> {
    let application = crate::composition::profile_generation_application(env)?;
    let context =
        match authorize_initial_generation_access(actor, role, profile_id, &application).await {
            Ok(value) => value,
            Err(error) => return failure(actor, error),
        };
    let body = match request.json::<InitialGenerationRequest>().await {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.correlation_id().as_str()),
    };
    let generation_id = match GenerationId::parse(body.generation_id()) {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.correlation_id().as_str()),
    };
    let expected = match AggregateVersion::new(body.expected_profile_version()) {
        Ok(value) => value,
        Err(_) => return invalid_request(actor.correlation_id().as_str()),
    };
    if matches!(body, InitialGenerationRequest::Prepare { .. })
        && context.status == application_ports::profiles::ProfileStatus::Ready
    {
        let evidence = crate::command_evidence::from_profile_initialization(
            request,
            actor,
            &generation_id,
            &body,
            true,
        )?;
        return match crate::profiles::profile_launch::issue_for_device(
            env, actor, role, profile_id, device_id, &evidence,
        )
        .await?
        {
            Ok(launch) => machine_json(&InitialGenerationPrepared::Launch { launch }),
            Err(error) => crate::profiles::profile_launch::application_failure(
                actor.correlation_id().as_str(),
                error,
            ),
        };
    }
    // Prepare may select READY but cannot mutate an object. Every DRAFT
    // mutation has the exact session/epoch/fence, not merely a device ID.
    if let Some(writer) = body.writer() {
        let authority = match writer_authority(profile_id, device_id, writer) {
            Ok(value) => value,
            Err(()) => return invalid_request(actor.correlation_id().as_str()),
        };
        if matches!(body, InitialGenerationRequest::Commit { .. }) {
            // The DO owns the commit gate and checks the live writer before
            // executing the existing D1 initialization use case.
            return forward_initial_commit(env, actor, &authority, body).await;
        }
        if let Err(error) = profile_generation_successor_commit(env)
            .prove_profile_generation_writer_authority(actor, &authority)
            .await
        {
            return successor_failure(actor.correlation_id().as_str(), error.class());
        }
    }

    // A commit replay is evaluated by the application before requiring DRAFT again.
    if !matches!(body, InitialGenerationRequest::Commit { .. }) {
        if let Err(error) =
            authorize_initial_generation(actor, role, profile_id, expected, &application).await
        {
            return failure(actor, error);
        }
    }
    match &body {
        InitialGenerationRequest::Prepare { .. } => {
            machine_json(&InitialGenerationPrepared::Initialize {
                generation_id: generation_id.as_str().to_owned(),
                expected_profile_version: expected.value(),
            })
        }
        InitialGenerationRequest::WriteAdmission {
            plaintext_digest, ..
        } => {
            if decode_lower_sha256(plaintext_digest).is_none() {
                return invalid_request(actor.correlation_id().as_str());
            }
            machine_json(&BridgeGenerationWriteAdmissionResponse::approved())
        }
        InitialGenerationRequest::UploadCapability {
            metadata_digest,
            container_digest,
            container_bytes,
            ..
        } => {
            let descriptor = GenerationObjectDescriptor::new(
                profile_id.clone(),
                generation_id.clone(),
                canonical_generation_object_key(
                    actor.tenant_scope().tenant_id(),
                    profile_id,
                    &generation_id,
                ),
                metadata_digest,
                container_digest,
                *container_bytes,
            );
            if let Err(error) = validate_initial_generation_object(actor, &descriptor) {
                return failure(actor, error);
            }
            let verifier = generation_object_verifier(env)?;
            match verifier
                .verify_generation_object_descriptor_exact(actor.tenant_scope(), &descriptor)
                .await
            {
                Ok(true) => {
                    return machine_json(&BridgeGenerationUploadCapabilityResponse::verified());
                }
                Ok(false) => {}
                Err(error) => {
                    return object_verify_failure(actor.correlation_id().as_str(), error.class());
                }
            }
            let signer = match generation_upload_capability_signer(env) {
                Ok(value) => value,
                Err(_) => return integrity_failure(actor.correlation_id().as_str()),
            };
            let time = match server_upload_signing_time() {
                Ok(value) => value,
                Err(_) => return integrity_failure(actor.correlation_id().as_str()),
            };
            let capability = match signer.sign_put(
                actor.tenant_scope(),
                &descriptor,
                &time,
                UPLOAD_CAPABILITY_EXPIRES_SECONDS,
            ) {
                Ok(value) => value,
                Err(error) => return signing_failure(actor.correlation_id().as_str(), error),
            };
            // DRAFT uses the same D1 lifecycle owner as READY: a signed
            // upload never escapes after an owner-authorized DELETE freeze.
            if profile_generation_successor_observer(env)?
                .reserve_generation_upload_capability(
                    actor,
                    &descriptor,
                    None,
                    expected.value(),
                    server_now(),
                )
                .await
                .is_err()
            {
                return dependency(actor.correlation_id().as_str());
            }
            machine_json(&BridgeGenerationUploadCapabilityResponse::upload_required(
                capability.url(),
                capability.headers(),
                capability.expires_seconds(),
            ))
        }
        InitialGenerationRequest::Commit { .. } => unreachable!("commit routed to Coordinator"),
    }
}

pub(crate) fn failure(actor: &ActorContext, error: GenerationOperationError) -> Result<Response> {
    use GenerationOperationError as E;
    let (status, code, title) = match error {
        E::NotFound => (404, "not_found", "Resource unavailable"),
        E::InvalidRequest => (
            400,
            "invalid_request",
            "Initial generation request is invalid",
        ),
        E::VersionConflict | E::Conflict => (
            409,
            "version_conflict",
            "Profile changed; refresh the application",
        ),
        E::InvalidState => (
            409,
            "invalid_state",
            "Profile is not awaiting an initial generation",
        ),
        E::IntegrityFailure => (
            409,
            "integrity_failure",
            "Initial generation verification failed",
        ),
        E::InternalFailure => (
            500,
            "internal_failure",
            "Initial generation operation failed",
        ),
        E::DependencyUnavailable => (
            503,
            "dependency_unavailable",
            "Initial generation dependency unavailable",
        ),
    };
    problem(actor.correlation_id().as_str(), status, code, title)
}
