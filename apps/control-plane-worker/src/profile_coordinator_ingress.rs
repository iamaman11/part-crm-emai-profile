use crate::access_session::{
    correlation_hint, membership_role, neutral_not_found, problem, resolve_active_request_actor,
};
use crate::bridge_machine::resolve_bridge_machine;
use application_ports::coordinator_ingress::{
    CoordinatorProjectionSnapshot, CoordinatorRuntimeOutcome, CoordinatorRuntimeResult,
};
use application_ports::generation_objects::ActiveGenerationObjectReferencePort;
use application_ports::identity::{ActiveMembershipPort, ActiveMembershipPortErrorClass};
use application_ports::{
    DeviceExecutionBlocker, DeviceExecutionPreconditionPort, DeviceExecutionReadiness,
};
use cloudflare_adapters::coordinator_ingress::{
    CloudflareCoordinatorClock, CloudflareCoordinatorIngressApplication,
};
use cloudflare_adapters::d1_active_membership::D1ActiveMembership;
use cloudflare_adapters::profile_coordinator::{
    native_activity_from_wire, native_activity_to_wire,
};
use control_plane_contract::coordinator_api::{
    CoordinatorCommandDto, CoordinatorCommandRequestDto, CoordinatorOutcomeDto,
    CoordinatorProjectionDto, CoordinatorReleaseDispositionDto, CoordinatorResponseDto,
    CoordinatorStatusDto,
};
use control_plane_contract::profile_generation_api::{
    BRIDGE_PROFILE_DELETE_READBACK_PATH_TEMPLATE, BRIDGE_PROFILE_DRAFT_OPEN_PATH_TEMPLATE,
    BRIDGE_PROFILE_LOCAL_COPY_READBACK_PATH_TEMPLATE, BRIDGE_PROFILE_OPEN_READBACK_PATH_TEMPLATE,
    BridgeDraftOpenRequest, BridgeDraftOpenResponse, BridgeProfileOpenReadback,
    BridgeReadyLocalCopyReadback, ProfileStatusDto,
};
use control_plane_contract::{D1_CATALOG_BINDING, PROFILE_COORDINATOR_BINDING};
use device_domain::DeviceJobTarget;
use identity_access_domain::MembershipRole;
use profile_platform_primitives::{
    ActorContext, AggregateVersion, CorrelationId, DeviceId, FencingToken, IdempotencyKey,
    LaunchIntentId, ProfileId, SessionId, TenantId, TenantScope,
};
use session_domain::coordinator::{CoordinatorStatus, ReleaseDisposition};
use use_cases::coordinator_ingress::{
    CoordinatorCommandInput, CoordinatorIngressOperationError, CoordinatorIngressRequest,
    ExecuteCoordinatorCommand, execute_prepared_coordinator_ingress, prepare_coordinator_ingress,
    prepare_coordinator_snapshot_ingress, prepare_machine_coordinator_ingress,
};
use worker::{Env, Error, Method, Request, Response, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BridgeCommandPolicy {
    Claim,
    ActiveSession,
    Release,
}

pub async fn dispatch(
    request: &mut Request,
    env: &Env,
    tenant_value: &str,
    profile_value: &str,
) -> Result<Response> {
    if request.path().starts_with("/bridge/") {
        return dispatch_bridge(request, env, tenant_value, profile_value).await;
    }
    dispatch_human(request, env, tenant_value, profile_value).await
}

async fn dispatch_human(
    request: &mut Request,
    env: &Env,
    tenant_value: &str,
    profile_value: &str,
) -> Result<Response> {
    if TenantId::parse(tenant_value.to_owned()).is_err() {
        return neutral_not_found(&correlation_hint(request));
    }
    let profile_id = match ProfileId::parse(profile_value.to_owned()) {
        Ok(value) => value,
        Err(_) => return neutral_not_found(&correlation_hint(request)),
    };
    let Some(actor) = resolve_active_request_actor(request, env, Some(tenant_value)).await? else {
        return neutral_not_found(&correlation_hint(request));
    };
    execute_authorized(
        request,
        env,
        &profile_id,
        actor.actor(),
        membership_role(&actor),
        None,
    )
    .await
}

async fn dispatch_bridge(
    request: &mut Request,
    env: &Env,
    tenant_value: &str,
    profile_value: &str,
) -> Result<Response> {
    let correlation_value = correlation_hint(request);
    let correlation_id = match CorrelationId::parse(correlation_value.clone()) {
        Ok(value) => value,
        Err(_) => return neutral_not_found(&correlation_value),
    };
    let tenant_id = match TenantId::parse(tenant_value.to_owned()) {
        Ok(value) => value,
        Err(_) => return neutral_not_found(correlation_id.as_str()),
    };
    let Some(machine) = resolve_bridge_machine(request, env, &correlation_id).await? else {
        return neutral_not_found(correlation_id.as_str());
    };
    if machine.tenant_id() != &tenant_id {
        return neutral_not_found(correlation_id.as_str());
    }

    let actor = ActorContext::new(
        TenantScope::new(tenant_id),
        machine.actor_id().clone(),
        correlation_id,
    );
    let memberships = D1ActiveMembership::new(env.d1(D1_CATALOG_BINDING)?);
    let role = match memberships
        .active_membership_role(actor.tenant_scope(), actor.actor_id())
        .await
    {
        Ok(Some(value)) => value,
        Ok(None) => return neutral_not_found(actor.correlation_id().as_str()),
        Err(error) => return membership_failure(actor.correlation_id().as_str(), error.class()),
    };

    use control_plane_contract::profile_generation_api::{
        BRIDGE_PROFILE_CLEANUP_PATH, BridgeCleanupCandidate, BridgeCleanupRequest,
        CLEANUP_PAGE_SIZE,
    };
    if request.method() == Method::Post
        && request.path() == BRIDGE_PROFILE_CLEANUP_PATH.replace("{tenantId}", tenant_value)
    {
        let body = match request.json::<BridgeCleanupRequest>().await {
            Ok(body) => body,
            Err(_) => return invalid_request(actor.correlation_id().as_str()),
        };
        let Ok(after) = body.after_profile_id.map(ProfileId::parse).transpose() else {
            return invalid_request(actor.correlation_id().as_str());
        };
        let rows = crate::composition::profile_generation_successor_observer(env)?
            .cleanup_candidates(
                &actor,
                machine.device_id(),
                role == MembershipRole::TenantOwner,
                after.as_ref(),
                CLEANUP_PAGE_SIZE as u32,
            )
            .await?;
        let page: Vec<_> = rows
            .into_iter()
            .map(|row| BridgeCleanupCandidate {
                profile_id: row.profile_id,
                generation_id: row.generation_id,
                local_version: row.local_version,
                deleted_version: row.deleted_version,
            })
            .collect();
        let mut response = Response::from_json(&page)?;
        response.headers_mut().set("cache-control", "no-store")?;
        return Ok(response);
    }
    let profile_id = match ProfileId::parse(profile_value.to_owned()) {
        Ok(value) => value,
        Err(_) => return neutral_not_found(actor.correlation_id().as_str()),
    };

    // DRAFT has no generation to redeem. Authorize the exact version and
    // issue an intent in the SAME Coordinator as READY, bound to this machine.
    let draft_path = BRIDGE_PROFILE_DRAFT_OPEN_PATH_TEMPLATE
        .replace("{tenantId}", tenant_value)
        .replace("{profileId}", profile_value);
    if request.method() == Method::Post && request.path() == draft_path {
        let body = match request.json::<BridgeDraftOpenRequest>().await {
            Ok(value) => value,
            Err(_) => return invalid_request(actor.correlation_id().as_str()),
        };
        let attempt = match LaunchIntentId::parse(body.attempt_id) {
            Ok(value) => value,
            Err(_) => return invalid_request(actor.correlation_id().as_str()),
        };
        let version = match AggregateVersion::new(body.profile_version) {
            Ok(value) => value,
            Err(_) => return invalid_request(actor.correlation_id().as_str()),
        };
        let profiles = crate::composition::profile_generation_application(env)?;
        match use_cases::generation_initialization::authorize_initial_generation(
            &actor,
            role,
            &profile_id,
            version,
            &profiles,
        )
        .await
        {
            Ok(()) => {}
            Err(use_cases::generations::GenerationOperationError::NotFound) => {
                return neutral_not_found(actor.correlation_id().as_str());
            }
            Err(
                use_cases::generations::GenerationOperationError::VersionConflict
                | use_cases::generations::GenerationOperationError::InvalidState,
            ) => {
                return problem(
                    actor.correlation_id().as_str(),
                    409,
                    "version_conflict",
                    "Profile changed; refresh the application",
                );
            }
            Err(_) => {
                return operation_error(
                    CoordinatorIngressOperationError::DependencyUnavailable,
                    actor.correlation_id().as_str(),
                );
            }
        }
        let material = format!(
            "draft-open-v1\n{}\n{}\n{}\n{}\n{}\n{}",
            actor.tenant_scope().tenant_id().as_str(),
            actor.actor_id().as_str(),
            profile_id.as_str(),
            machine.device_id().as_str(),
            version.value(),
            attempt.as_str(),
        );
        let intent =
            match crate::profiles::profile_launch::profile_launch_coordinator::ensure_bridge_launch_intent(
                env, &actor, role, &profile_id, machine.device_id(), &material,
            )
            .await
            {
                Ok(value) => value,
                Err(error) => return crate::profiles::profile_launch::application_failure(
                    actor.correlation_id().as_str(), error,
                ),
            };
        let mut response = Response::from_json(&BridgeDraftOpenResponse {
            profile_id: profile_id.as_str().to_owned(),
            profile_version: version.value(),
            launch_intent_id: intent.as_str().to_owned(),
        })?;
        response.headers_mut().set("cache-control", "no-store")?;
        return Ok(response);
    }

    // Read-only state and Profile Operate authorization from the same
    // existing initialization context, including DRAFT without a generation.
    let open_path = BRIDGE_PROFILE_OPEN_READBACK_PATH_TEMPLATE
        .replace("{tenantId}", tenant_value)
        .replace("{profileId}", profile_value);
    if request.method() == Method::Get && request.path() == open_path {
        let application = crate::composition::profile_generation_application(env)?;
        let context =
            match use_cases::generation_initialization::authorize_initial_generation_access(
                &actor,
                role,
                &profile_id,
                &application,
            )
            .await
            {
                Ok(value) => value,
                Err(_) => return neutral_not_found(actor.correlation_id().as_str()),
            };
        use application_ports::profiles::ProfileStatus;
        let (status, generation_id, device_authorized) =
            match (context.status, context.active_generation_id.as_ref()) {
                (ProfileStatus::Draft, None) => (ProfileStatusDto::Draft, None, false),
                (ProfileStatus::Ready, Some(generation)) => {
                    let preconditions = crate::composition::device_execution_preconditions(env)?;
                    let reference = match preconditions
                        .load_active_verified_generation_object(actor.tenant_scope(), &profile_id)
                        .await
                    {
                        Ok(Some(value)) if value.generation_id() == generation => value,
                        _ => return neutral_not_found(actor.correlation_id().as_str()),
                    };
                    let target = DeviceJobTarget::new(
                        actor.tenant_scope().tenant_id().clone(),
                        machine.device_id().clone(),
                        profile_id.clone(),
                        reference.generation_id().clone(),
                    );
                    let authorized = match preconditions
                        .evaluate_device_execution(&actor, &target)
                        .await
                    {
                        Ok(DeviceExecutionReadiness::Ready) => true,
                        Ok(DeviceExecutionReadiness::Blocked(
                            DeviceExecutionBlocker::DeviceUnauthorized,
                        )) => false,
                        _ => return neutral_not_found(actor.correlation_id().as_str()),
                    };
                    (
                        ProfileStatusDto::Ready,
                        Some(generation.as_str().to_owned()),
                        authorized,
                    )
                }
                _ => return neutral_not_found(actor.correlation_id().as_str()),
            };
        let mut response = Response::from_json(&BridgeProfileOpenReadback {
            profile_id: profile_id.as_str().to_owned(),
            profile_version: context.version.value(),
            status,
            generation_id,
            device_authorized,
        })?;
        response.headers_mut().set("cache-control", "no-store")?;
        return Ok(response);
    }

    // This is the existing profile projection owner, served only through the
    // authenticated device-proof ingress. Never accept a browser's Delete
    // receipt as authorization to erase native Firefox files.
    let terminal_path = BRIDGE_PROFILE_DELETE_READBACK_PATH_TEMPLATE
        .replace("{tenantId}", tenant_value)
        .replace("{profileId}", profile_value);
    if request.method() == Method::Get && request.path() == terminal_path {
        if role != MembershipRole::TenantOwner {
            return neutral_not_found(actor.correlation_id().as_str());
        }
        let application = crate::composition::profile_application(env)?;
        let confirmed =
            use_cases::profiles::get_visible_profile(&actor, role, &application, &profile_id).await;
        return match confirmed {
            Ok(profile)
                if profile.status() == application_ports::profiles::ProfileStatus::Deleted =>
            {
                Response::from_json(&crate::profiles::profile_projection(&profile, false))
            }
            _ => neutral_not_found(actor.correlation_id().as_str()),
        };
    }

    // This is a separate, read-only authority: READY must never be accepted by
    // the terminal Delete route. The local machine discards bytes only after
    // its own exact marker/dirty/native-lock checks under root OS admission.
    let ready_path = BRIDGE_PROFILE_LOCAL_COPY_READBACK_PATH_TEMPLATE
        .replace("{tenantId}", tenant_value)
        .replace("{profileId}", profile_value);
    if request.method() == Method::Get && request.path() == ready_path {
        if role != MembershipRole::TenantOwner {
            return neutral_not_found(actor.correlation_id().as_str());
        }
        let application = crate::composition::profile_application(env)?;
        let profile =
            match use_cases::profiles::get_visible_profile(&actor, role, &application, &profile_id)
                .await
            {
                Ok(value)
                    if value.status() == application_ports::profiles::ProfileStatus::Ready =>
                {
                    value
                }
                _ => return neutral_not_found(actor.correlation_id().as_str()),
            };
        let preconditions = crate::composition::device_execution_preconditions(env)?;
        let reference = match preconditions
            .load_active_verified_generation_object(actor.tenant_scope(), &profile_id)
            .await
        {
            Ok(Some(value)) => value,
            _ => return neutral_not_found(actor.correlation_id().as_str()),
        };
        if profile.active_generation_id() != Some(reference.generation_id()) {
            return neutral_not_found(actor.correlation_id().as_str());
        }
        let target = DeviceJobTarget::new(
            actor.tenant_scope().tenant_id().clone(),
            machine.device_id().clone(),
            profile_id.clone(),
            reference.generation_id().clone(),
        );
        if !matches!(
            preconditions
                .evaluate_device_execution(&actor, &target)
                .await,
            Ok(DeviceExecutionReadiness::Ready)
        ) {
            return neutral_not_found(actor.correlation_id().as_str());
        }
        let mut response = Response::from_json(&BridgeReadyLocalCopyReadback {
            profile_id: profile_id.as_str().to_owned(),
            profile_version: profile.version().value(),
            generation_id: reference.generation_id().as_str().to_owned(),
        })?;
        response.headers_mut().set("cache-control", "no-store")?;
        return Ok(response);
    }

    execute_authorized(
        request,
        env,
        &profile_id,
        &actor,
        role,
        Some(machine.device_id()),
    )
    .await
}

async fn execute_authorized(
    request: &mut Request,
    env: &Env,
    profile_id: &ProfileId,
    actor: &ActorContext,
    role: MembershipRole,
    bridge_device: Option<&DeviceId>,
) -> Result<Response> {
    let bridge_operation = bridge_device.and_then(|_| {
        crate::profile_generation_successor_ingress::operation(&request.path(), request.method())
    });
    if let Some(device_id) = bridge_device
        && bridge_operation == Some(crate::profile_generation_successor_ingress::BridgeGenerationMachineOperation::Initialize)
    {
        // A DRAFT profile has no coordinator lease or base generation. Initialization owns its
        // Profile Operate check and atomic DRAFT/version/device validation, after CNG authentication.
        return crate::profile_generation_successor_ingress::dispatch_authorized(request, env, profile_id, actor, device_id, crate::profile_generation_successor_ingress::BridgeGenerationMachineOperation::Initialize, role).await;
    }
    let application = CloudflareCoordinatorIngressApplication::new(
        env,
        D1_CATALOG_BINDING,
        PROFILE_COORDINATOR_BINDING,
    );
    let prepared = if bridge_device.is_some() && bridge_operation.is_none() {
        let profiles = crate::composition::profile_generation_application(env)?;
        prepare_machine_coordinator_ingress(actor, role, profile_id, &profiles).await
    } else if bridge_device.is_none() && request.method() == Method::Get {
        prepare_coordinator_snapshot_ingress(actor, role, profile_id, &application).await
    } else {
        prepare_coordinator_ingress(actor, role, profile_id, &application).await
    };
    let access = match prepared {
        Ok(value) => value,
        Err(error) => return operation_error(error, actor.correlation_id().as_str()),
    };

    if let Some(device_id) = bridge_device
        && let Some(operation) = bridge_operation
    {
        return crate::profile_generation_successor_ingress::dispatch_authorized(
            request, env, profile_id, actor, device_id, operation, role,
        )
        .await;
    }

    let (command, bridge_policy) = match request.method() {
        Method::Get => (CoordinatorIngressRequest::Snapshot, None),
        Method::Post => {
            let body = match request.json::<CoordinatorCommandRequestDto>().await {
                Ok(value) => value,
                Err(_) => return invalid_request(actor.correlation_id().as_str()),
            };
            // Only a machine-authenticated owner may report native activity.
            if bridge_device.is_none()
                && matches!(
                    &body.command,
                    CoordinatorCommandDto::RenewLease {
                        native_activity: Some(_),
                        ..
                    }
                )
            {
                return invalid_request(actor.correlation_id().as_str());
            }
            let bridge_policy = match bridge_device {
                Some(device_id) => match bridge_command_policy(&body.command, device_id) {
                    Ok(value) => Some(value),
                    Err(()) => return neutral_not_found(actor.correlation_id().as_str()),
                },
                None => None,
            };
            let command = match into_application(body) {
                Ok(value) => value,
                Err(()) => return invalid_request(actor.correlation_id().as_str()),
            };
            (CoordinatorIngressRequest::Command(command), bridge_policy)
        }
        _ => return neutral_not_found(actor.correlation_id().as_str()),
    };

    let application = if bridge_policy == Some(BridgeCommandPolicy::Release) {
        application.with_machine_release(
            actor,
            bridge_device.ok_or_else(|| Error::RustError("Missing machine".to_owned()))?,
        )
    } else {
        application
    };
    let clock = CloudflareCoordinatorClock;
    if bridge_policy == Some(BridgeCommandPolicy::ActiveSession) {
        let snapshot = match execute_prepared_coordinator_ingress(
            actor,
            role,
            &access,
            &application,
            &clock,
            CoordinatorIngressRequest::Snapshot,
        )
        .await
        {
            Ok(value) => value,
            Err(error) => return operation_error(error, actor.correlation_id().as_str()),
        };
        if snapshot.projection().active_device_id() != bridge_device {
            return neutral_not_found(actor.correlation_id().as_str());
        }
    }

    let result = match execute_prepared_coordinator_ingress(
        actor,
        role,
        &access,
        &application,
        &clock,
        command,
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return operation_error(error, actor.correlation_id().as_str()),
    };
    let mut response = Response::from_json(&coordinator_response(&result))?;
    if bridge_device.is_some() || request.method() == Method::Get {
        response.headers_mut().set("cache-control", "no-store")?;
        response.headers_mut().set("pragma", "no-cache")?;
    }
    Ok(response)
}

fn bridge_command_policy(
    command: &CoordinatorCommandDto,
    device_id: &DeviceId,
) -> Result<BridgeCommandPolicy, ()> {
    match command {
        CoordinatorCommandDto::Claim {
            device_id: claimed_device,
            ..
        } if claimed_device == device_id.as_str() => Ok(BridgeCommandPolicy::Claim),
        CoordinatorCommandDto::Heartbeat { .. } | CoordinatorCommandDto::RenewLease { .. } => {
            Ok(BridgeCommandPolicy::ActiveSession)
        }
        CoordinatorCommandDto::Release { .. } => Ok(BridgeCommandPolicy::Release),
        CoordinatorCommandDto::IssueLaunchIntent { .. }
        | CoordinatorCommandDto::Claim { .. }
        | CoordinatorCommandDto::BeginDrain
        | CoordinatorCommandDto::MarkRecovered => Err(()),
    }
}

fn membership_failure(
    correlation_id: &str,
    class: ActiveMembershipPortErrorClass,
) -> Result<Response> {
    match class {
        ActiveMembershipPortErrorClass::IntegrityFailure => problem(
            correlation_id,
            500,
            "integrity_failure",
            "Integrity Failure",
        ),
        ActiveMembershipPortErrorClass::DependencyUnavailable => problem(
            correlation_id,
            503,
            "dependency_unavailable",
            "Dependency Unavailable",
        ),
    }
}

fn operation_error(
    error: CoordinatorIngressOperationError,
    correlation_id: &str,
) -> Result<Response> {
    match error {
        CoordinatorIngressOperationError::InvalidRequest => invalid_request(correlation_id),
        CoordinatorIngressOperationError::NotFound => neutral_not_found(correlation_id),
        CoordinatorIngressOperationError::Conflict => {
            problem(correlation_id, 409, "conflict", "Conflict")
        }
        CoordinatorIngressOperationError::IntegrityFailure
        | CoordinatorIngressOperationError::InternalFailure
        | CoordinatorIngressOperationError::DependencyUnavailable => {
            Err(Error::RustError(error.to_string()))
        }
    }
}

fn invalid_request(correlation_id: &str) -> Result<Response> {
    problem(correlation_id, 400, "invalid_request", "Invalid Request")
}

fn into_application(value: CoordinatorCommandRequestDto) -> Result<ExecuteCoordinatorCommand, ()> {
    Ok(ExecuteCoordinatorCommand::new(
        IdempotencyKey::parse(value.idempotency_key).map_err(|_| ())?,
        value.sequence,
        AggregateVersion::new(value.expected_version).map_err(|_| ())?,
        command_into_application(value.command)?,
    ))
}

fn command_into_application(value: CoordinatorCommandDto) -> Result<CoordinatorCommandInput, ()> {
    Ok(match value {
        CoordinatorCommandDto::IssueLaunchIntent {
            launch_intent_id,
            device_id,
            expires_in_ms,
        } => CoordinatorCommandInput::IssueLaunchIntent {
            launch_intent_id: LaunchIntentId::parse(launch_intent_id).map_err(|_| ())?,
            device_id: DeviceId::parse(device_id).map_err(|_| ())?,
            expires_in_ms,
        },
        CoordinatorCommandDto::Claim {
            launch_intent_id,
            device_id,
            session_id,
        } => CoordinatorCommandInput::Claim {
            launch_intent_id: LaunchIntentId::parse(launch_intent_id).map_err(|_| ())?,
            device_id: DeviceId::parse(device_id).map_err(|_| ())?,
            session_id: SessionId::parse(session_id).map_err(|_| ())?,
        },
        CoordinatorCommandDto::Heartbeat {
            session_id,
            epoch,
            fencing_token,
        } => CoordinatorCommandInput::Heartbeat {
            session_id: SessionId::parse(session_id).map_err(|_| ())?,
            epoch,
            fencing_token: FencingToken::parse(fencing_token).map_err(|_| ())?,
        },
        CoordinatorCommandDto::RenewLease {
            session_id,
            epoch,
            fencing_token,
            native_activity,
        } => CoordinatorCommandInput::RenewLease {
            session_id: SessionId::parse(session_id).map_err(|_| ())?,
            epoch,
            fencing_token: FencingToken::parse(fencing_token).map_err(|_| ())?,
            native_activity: native_activity.map(native_activity_from_wire),
        },
        CoordinatorCommandDto::Release {
            session_id,
            epoch,
            fencing_token,
            disposition,
        } => CoordinatorCommandInput::Release {
            session_id: SessionId::parse(session_id).map_err(|_| ())?,
            epoch,
            fencing_token: FencingToken::parse(fencing_token).map_err(|_| ())?,
            disposition: release_disposition(disposition),
        },
        CoordinatorCommandDto::BeginDrain => CoordinatorCommandInput::BeginDrain,
        CoordinatorCommandDto::MarkRecovered => CoordinatorCommandInput::MarkRecovered,
    })
}

const fn release_disposition(value: CoordinatorReleaseDispositionDto) -> ReleaseDisposition {
    match value {
        CoordinatorReleaseDispositionDto::Clean => ReleaseDisposition::Clean,
        CoordinatorReleaseDispositionDto::Dirty => ReleaseDisposition::Dirty,
        CoordinatorReleaseDispositionDto::Uncertain => ReleaseDisposition::Uncertain,
    }
}

fn coordinator_response(value: &CoordinatorRuntimeResult) -> CoordinatorResponseDto {
    CoordinatorResponseDto {
        outcome: coordinator_outcome(value.outcome()),
        version: value.version().value(),
        sequence: value.sequence(),
        replayed: value.replayed(),
        fencing_token: value.fencing_token().map(|token| token.as_str().to_owned()),
        epoch: value.epoch(),
        projection: coordinator_projection(value.projection()),
    }
}

fn coordinator_projection(value: &CoordinatorProjectionSnapshot) -> CoordinatorProjectionDto {
    CoordinatorProjectionDto {
        tenant_id: value.tenant_id().as_str().to_owned(),
        profile_id: value.profile_id().as_str().to_owned(),
        status: coordinator_status(value.status()),
        version: value.version().value(),
        sequence: value.sequence(),
        next_epoch: value.next_epoch(),
        active_session_id: value
            .active_session_id()
            .map(|item| item.as_str().to_owned()),
        active_device_id: value
            .active_device_id()
            .map(|item| item.as_str().to_owned()),
        active_epoch: value.active_epoch(),
        idle_expires_at_ms: value.idle_expires_at().map(|item| item.value()),
        hard_expires_at_ms: value.hard_expires_at().map(|item| item.value()),
        drain_deadline_ms: value.drain_deadline().map(|item| item.value()),
        pending_launch_intent_id: value
            .pending_launch_intent_id()
            .map(|item| item.as_str().to_owned()),
        pending_intent_expires_at_ms: value.pending_intent_expires_at().map(|item| item.value()),
        native_activity: value.native_activity().map(native_activity_to_wire),
    }
}

const fn coordinator_status(value: CoordinatorStatus) -> CoordinatorStatusDto {
    match value {
        CoordinatorStatus::Idle => CoordinatorStatusDto::Idle,
        CoordinatorStatus::Active => CoordinatorStatusDto::Active,
        CoordinatorStatus::Draining => CoordinatorStatusDto::Draining,
        CoordinatorStatus::Dirty => CoordinatorStatusDto::Dirty,
        CoordinatorStatus::Uncertain => CoordinatorStatusDto::Uncertain,
    }
}

const fn coordinator_outcome(value: CoordinatorRuntimeOutcome) -> CoordinatorOutcomeDto {
    match value {
        CoordinatorRuntimeOutcome::Snapshot => CoordinatorOutcomeDto::Snapshot,
        CoordinatorRuntimeOutcome::LaunchIntentIssued => CoordinatorOutcomeDto::LaunchIntentIssued,
        CoordinatorRuntimeOutcome::LeaseClaimed => CoordinatorOutcomeDto::LeaseClaimed,
        CoordinatorRuntimeOutcome::HeartbeatAccepted => CoordinatorOutcomeDto::HeartbeatAccepted,
        CoordinatorRuntimeOutcome::Released => CoordinatorOutcomeDto::Released,
        CoordinatorRuntimeOutcome::DrainStarted => CoordinatorOutcomeDto::DrainStarted,
        CoordinatorRuntimeOutcome::TimedOut => CoordinatorOutcomeDto::TimedOut,
        CoordinatorRuntimeOutcome::LaunchIntentExpired => {
            CoordinatorOutcomeDto::LaunchIntentExpired
        }
        CoordinatorRuntimeOutcome::Recovered => CoordinatorOutcomeDto::Recovered,
        CoordinatorRuntimeOutcome::NoChange => CoordinatorOutcomeDto::NoChange,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BridgeCommandPolicy, bridge_command_policy, coordinator_outcome, coordinator_status,
        into_application, release_disposition,
    };
    use application_ports::coordinator_ingress::CoordinatorRuntimeOutcome;
    use control_plane_contract::coordinator_api::{
        CoordinatorCommandDto, CoordinatorCommandRequestDto, CoordinatorOutcomeDto,
        CoordinatorReleaseDispositionDto, CoordinatorStatusDto,
    };
    use profile_platform_primitives::DeviceId;
    use session_domain::coordinator::{CoordinatorStatus, ReleaseDisposition};

    #[test]
    fn canonical_request_preserves_unknown_field_tolerance_before_application_validation() {
        let body = r#"{
            "idempotency_key":"invalid-until-application-layer",
            "sequence":0,
            "expected_version":0,
            "extra":"accepted",
            "command":{"type":"begin_drain","extra_command":"accepted"}
        }"#;
        let decoded = serde_json::from_str::<CoordinatorCommandRequestDto>(body)
            .expect("wire DTO remains tolerant and defers application validation");
        assert!(into_application(decoded).is_err());
    }

    #[test]
    fn bridge_machine_can_only_claim_its_device_or_continue_its_active_session()
    -> Result<(), Box<dyn std::error::Error>> {
        let device = DeviceId::parse("device_01JBRIDGE")?;
        let claim = CoordinatorCommandDto::Claim {
            launch_intent_id: "launch_01JBRIDGE".to_owned(),
            device_id: device.as_str().to_owned(),
            session_id: "session_01JBRIDGE".to_owned(),
        };
        assert_eq!(
            bridge_command_policy(&claim, &device),
            Ok(BridgeCommandPolicy::Claim)
        );
        let wrong_device = CoordinatorCommandDto::Claim {
            launch_intent_id: "launch_01JBRIDGE".to_owned(),
            device_id: "device_02JBRIDGE".to_owned(),
            session_id: "session_01JBRIDGE".to_owned(),
        };
        assert_eq!(bridge_command_policy(&wrong_device, &device), Err(()));
        assert_eq!(
            bridge_command_policy(
                &CoordinatorCommandDto::Heartbeat {
                    session_id: "session_01JBRIDGE".to_owned(),
                    epoch: 1,
                    fencing_token: "fence_01JBRIDGE".to_owned(),
                },
                &device,
            ),
            Ok(BridgeCommandPolicy::ActiveSession)
        );
        assert_eq!(
            bridge_command_policy(
                &CoordinatorCommandDto::Release {
                    session_id: "session_01JBRIDGE".to_owned(),
                    epoch: 1,
                    fencing_token: "fence_01JBRIDGE".to_owned(),
                    disposition: CoordinatorReleaseDispositionDto::Clean,
                },
                &device,
            ),
            Ok(BridgeCommandPolicy::Release)
        );
        assert_eq!(
            bridge_command_policy(&CoordinatorCommandDto::BeginDrain, &device),
            Err(())
        );
        Ok(())
    }

    #[test]
    fn domain_and_application_enums_map_exhaustively_to_public_wire_enums() {
        assert_eq!(
            coordinator_status(CoordinatorStatus::Idle),
            CoordinatorStatusDto::Idle
        );
        assert_eq!(
            coordinator_status(CoordinatorStatus::Uncertain),
            CoordinatorStatusDto::Uncertain
        );
        assert_eq!(
            coordinator_outcome(CoordinatorRuntimeOutcome::LaunchIntentExpired),
            CoordinatorOutcomeDto::LaunchIntentExpired
        );
        assert_eq!(
            release_disposition(CoordinatorReleaseDispositionDto::Dirty),
            ReleaseDisposition::Dirty
        );
    }
}
