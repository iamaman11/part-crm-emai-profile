#![forbid(unsafe_code)]

mod access_session;
mod bridge_machine;
mod capability_gate;
mod client_mail_query;
mod client_mail_send;
mod clients;
mod command_evidence;
mod composition;
mod device_application;
mod device_binding_governance;
mod device_generation_commit;
mod device_generation_upload_capability;
mod device_jobs;
mod identity;
mod integration_events;
mod mailbox_bindings;
mod mailbox_client_association_composition;
mod mailbox_client_associations;
mod mailbox_gmail_oauth;
mod mailbox_jobs;
mod mailbox_microsoft_graph_oauth;
mod mailbox_queue_evidence;
mod mailbox_scheduling;
mod mailbox_standards_onboarding;
mod notifications;
mod operator_queries;
mod profile_coordinator;
mod profile_coordinator_ingress;
mod profile_generation_successor_ingress;
mod profile_generations;
mod profiles;
mod realtime_contract;
mod realtime_fanout;
mod realtime_notifications;
mod request_evidence;

pub use profile_coordinator::ProfileCoordinator;
pub use realtime_notifications::NotificationHub;

use access_session::{session_response, tenant_contexts_response};
use capability_gate::{ActivationUnit, RuntimeCapabilityContext, RuntimeSurface};
use cloudflare_adapters::control_plane_queue::ControlPlaneQueueMessage;
use cloudflare_adapters::d1_catalog::D1CatalogRepository;
use cloudflare_adapters::d1_idempotency::D1IdempotencyRepository;
use cloudflare_adapters::d1_identity_acl::D1IdentityAclRepository;
use cloudflare_adapters::d1_mailboxes::D1MailboxRepository;
use cloudflare_adapters::d1_notification_operations::D1NotificationOperationsRepository;
use control_plane_contract::public_api::HealthResponse;
use control_plane_contract::{
    D1_CATALOG_BINDING, PROFILE_COORDINATOR_BINDING, R2_PROFILES_BINDING, RouteClass,
    STATIC_ASSETS_BINDING, classify_route, health_payload,
};
use profile_platform_primitives::{ActorId, ProfileId, TenantId};
use session_domain::coordinator::coordinator_object_name;
use worker::{
    Context, Env, Error, MessageBatch, MessageExt, Method, Request, Response, Result,
    ScheduleContext, ScheduledEvent, event,
};

#[event(fetch, respond_with_errors)]
pub async fn main(mut request: Request, env: Env, _context: Context) -> Result<Response> {
    let path = request.path();
    let route = classify_route(request.method().as_ref(), &path);
    let capability_context = if matches!(
        route,
        RouteClass::HealthApi
            | RouteClass::DynamicRouteNotFound
            | RouteClass::BridgeDeniedByDefault
            | RouteClass::StaticAssets
    ) {
        None
    } else {
        match RuntimeCapabilityContext::from_env(&env) {
            Ok(context) => Some(context),
            Err(_) => return Response::error("Capability Profile Unavailable", 503),
        }
    };

    if let Some(context) = capability_context.as_ref()
        && !context.route_enabled(route, &path)
    {
        return Response::error("Not Found", 404);
    }

    match route {
        RouteClass::HealthApi => health_response(),
        RouteClass::BindingProbeApi => {
            binding_probe(&env, require_capability_context(&capability_context)?)
        }
        RouteClass::DynamicRouteNotFound | RouteClass::BridgeDeniedByDefault => {
            Response::error("Not Found", 404)
        }
        RouteClass::StaticAssets => {
            env.assets(STATIC_ASSETS_BINDING)?
                .fetch_request(request)
                .await
        }
        RouteClass::AuthenticatedSessionApi => {
            capability_session_response(
                &request,
                &env,
                require_capability_context(&capability_context)?,
            )
            .await
        }
        RouteClass::AuthenticatedTenantContextsApi => {
            tenant_contexts_response(&request, &env).await
        }
        RouteClass::DeviceInstallerApi => {
            device_application::installer(
                &request,
                &env,
                require_capability_context(&capability_context)?,
            )
            .await
        }
        RouteClass::DevicePairingCollectionApi
        | RouteClass::DeviceRegistrationApi
        | RouteClass::DevicePairingAuthorizationApi
        | RouteClass::DevicePairingCompletionApi
        | RouteClass::DeviceSessionChallengeApi
        | RouteClass::DeviceSessionCollectionApi => {
            device_application::dispatch(route, &mut request, &env).await
        }
        RouteClass::ClientCollectionApi
        | RouteClass::ClientResourceApi
        | RouteClass::ClientArchiveApi
        | RouteClass::ClientContactApi
        | RouteClass::ClientMergeApi
        | RouteClass::ClientHistoryApi
        | RouteClass::ClientGrantApi => clients::dispatch(route, &mut request, &env).await,
        RouteClass::ClientMailSearchApi | RouteClass::ClientMailMessageApi => {
            client_mail_query::dispatch(route, &mut request, &env).await
        }
        RouteClass::ClientMailSendApi => client_mail_send::dispatch(&mut request, &env).await,
        RouteClass::ProfileCollectionApi if request.method() == Method::Get => {
            operator_queries::dispatch(route, &request, &env).await
        }
        RouteClass::ProfileCollectionApi
        | RouteClass::ProfileResourceApi
        | RouteClass::ProfileLaunchApi
        | RouteClass::ProfileAssignmentApi
        | RouteClass::ProfileGrantApi => profiles::dispatch(route, &mut request, &env).await,
        RouteClass::ProfileCoordinatorApi => dispatch_profile_coordinator(&mut request, &env).await,
        RouteClass::ProfileGenerationCollectionApi
        | RouteClass::ProfileGenerationResourceApi
        | RouteClass::ProfileGenerationVerifyApi
        | RouteClass::ProfileGenerationActivateApi
        | RouteClass::ProfileGenerationDeactivateApi
        | RouteClass::ProfileGenerationQuarantineApi => {
            profile_generations::dispatch(route, &mut request, &env).await
        }
        RouteClass::MailboxBindingCollectionApi if request.method() == Method::Get => {
            operator_queries::dispatch(route, &request, &env).await
        }
        RouteClass::MailboxBindingResourceApi
            if mailbox_standards_onboarding::is_request(&path) =>
        {
            mailbox_standards_onboarding::handle(request, &env, route).await
        }
        RouteClass::MailboxBindingResourceApi
            if mailbox_gmail_oauth::is_gmail_oauth_path(&path) =>
        {
            mailbox_gmail_oauth::dispatch(&mut request, &env).await
        }
        RouteClass::MailboxBindingResourceApi
            if mailbox_microsoft_graph_oauth::is_microsoft_graph_oauth_path(&path) =>
        {
            mailbox_microsoft_graph_oauth::dispatch(&mut request, &env).await
        }
        RouteClass::MailboxBindingResourceApi
            if mailbox_client_associations::is_client_association_path(&path) =>
        {
            mailbox_client_associations::dispatch(&mut request, &env).await
        }
        RouteClass::MailboxBindingCollectionApi
        | RouteClass::MailboxBindingResourceApi
        | RouteClass::MailboxBindingRevokeApi
        | RouteClass::MailboxBrowserExecutionBindApi => {
            mailbox_bindings::dispatch(route, &mut request, &env).await
        }
        RouteClass::MailboxJobCollectionApi
        | RouteClass::MailboxJobResourceApi
        | RouteClass::MailboxJobRunApi => mailbox_jobs::dispatch(route, &mut request, &env).await,
        RouteClass::DeviceBindingResourceApi | RouteClass::DeviceBindingRevokeApi => {
            device_binding_governance::dispatch(route, &mut request, &env).await
        }
        RouteClass::DeviceJobClaimableApi
        | RouteClass::DeviceJobClaimApi
        | RouteClass::DeviceJobHeartbeatApi
        | RouteClass::DeviceJobOutcomeApi => device_jobs::dispatch(route, &mut request, &env).await,
        RouteClass::DeviceGenerationUploadCapabilityApi => {
            device_generation_upload_capability::dispatch(&mut request, &env).await
        }
        RouteClass::DeviceGenerationCommitApi => {
            device_generation_commit::dispatch(&mut request, &env).await
        }
        RouteClass::NotificationEventCollectionApi
        | RouteClass::NotificationEventAckApi
        | RouteClass::NotificationReplayCollectionApi
        | RouteClass::NotificationOperationsApi => {
            notifications::dispatch(route, &mut request, &env).await
        }
        RouteClass::MembershipCollectionApi => {
            operator_queries::dispatch(route, &request, &env).await
        }
        RouteClass::OwnerBootstrapApi
        | RouteClass::OwnerTransferApi
        | RouteClass::InvitationCollectionApi
        | RouteClass::InvitationAcceptApi
        | RouteClass::MembershipStatusApi => identity::dispatch(route, &mut request, &env).await,
    }
}

#[event(queue)]
pub async fn control_plane_queue(
    message_batch: MessageBatch<ControlPlaneQueueMessage>,
    env: Env,
    _context: Context,
) -> Result<()> {
    let capability_context = RuntimeCapabilityContext::from_env(&env)?;
    for message in message_batch.messages()? {
        let body = message.body().clone();
        if !capability_context.surface_enabled(queue_surface(&body)) {
            message.retry();
            continue;
        }
        match body {
            ControlPlaneQueueMessage::IntegrationEvent(event) => {
                integration_events::consume_one(&message, event, &env).await?;
            }
            ControlPlaneQueueMessage::MailboxJob(job) => {
                mailbox_scheduling::consume_one(&message, job, &env).await?;
            }
        }
    }
    Ok(())
}

#[event(scheduled)]
pub async fn control_plane_schedule(_event: ScheduledEvent, env: Env, _context: ScheduleContext) {
    let capability_context = match RuntimeCapabilityContext::from_env(&env) {
        Ok(context) => context,
        Err(_) => {
            worker::console_error!("scheduled capability profile unavailable");
            return;
        }
    };
    if capability_context.surface_enabled(RuntimeSurface::ScheduleIntegrationEvents)
        && integration_events::dispatch_pending(&env).await.is_err()
    {
        worker::console_error!("notification scheduled operation failed");
    }
    if capability_context.surface_enabled(RuntimeSurface::ScheduleMailboxJobs)
        && mailbox_scheduling::dispatch_pending(&env).await.is_err()
    {
        worker::console_error!("mailbox scheduled operation failed");
    }
    // BrowserProfiles is an existing activation unit. Scheduled replay only
    // continues D1-frozen, owner-authorized deletes after signed PUT expiry.
    if capability_context.unit_enabled(ActivationUnit::BrowserProfiles)
        && profiles::resume_due_profile_deletes(&env).await.is_err()
    {
        worker::console_error!("profile delete scheduled replay failed");
    }
}

const fn queue_surface(message: &ControlPlaneQueueMessage) -> RuntimeSurface {
    match message {
        ControlPlaneQueueMessage::IntegrationEvent(_) => RuntimeSurface::QueueIntegrationEvents,
        ControlPlaneQueueMessage::MailboxJob(_) => RuntimeSurface::QueueMailboxJobs,
    }
}

fn require_capability_context(
    context: &Option<RuntimeCapabilityContext>,
) -> Result<&RuntimeCapabilityContext> {
    context.as_ref().ok_or_else(|| {
        Error::RustError("capability context missing for governed runtime surface".to_owned())
    })
}

async fn capability_session_response(
    request: &Request,
    env: &Env,
    capability_context: &RuntimeCapabilityContext,
) -> Result<Response> {
    session_response(request, env, capability_context.profile()).await
}

fn health_response() -> Result<Response> {
    let payload = health_payload();
    Response::from_json(&HealthResponse {
        status: payload.status.to_owned(),
        contract_version: payload.contract_version.to_owned(),
    })
}

async fn dispatch_profile_coordinator(request: &mut Request, env: &Env) -> Result<Response> {
    let path = request.path();
    let segments: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let tenant_id = segments.get(3).copied().unwrap_or_default();
    let profile_id = segments.get(5).copied().unwrap_or_default();
    profile_coordinator_ingress::dispatch(request, env, tenant_id, profile_id).await
}

fn binding_probe(env: &Env, capability_context: &RuntimeCapabilityContext) -> Result<Response> {
    let catalog = env.d1(D1_CATALOG_BINDING)?;
    let _catalog_repository = D1CatalogRepository::new(catalog);
    let identity_catalog = env.d1(D1_CATALOG_BINDING)?;
    let _identity_acl_repository = D1IdentityAclRepository::new(identity_catalog);
    let mailbox_catalog = env.d1(D1_CATALOG_BINDING)?;
    let _mailbox_repository = D1MailboxRepository::new(mailbox_catalog);
    let notification_catalog = env.d1(D1_CATALOG_BINDING)?;
    let _notification_operations_repository =
        D1NotificationOperationsRepository::new(notification_catalog);
    let idempotency_catalog = env.d1(D1_CATALOG_BINDING)?;
    let _idempotency_repository = D1IdempotencyRepository::new(idempotency_catalog);
    let profile_objects = env.bucket(R2_PROFILES_BINDING)?;
    let _generation_upload_signer = composition::generation_upload_capability_signer(env)?;
    let _integration_events_queue =
        env.queue(integration_events::INTEGRATION_EVENTS_QUEUE_BINDING)?;
    if capability_context.unit_enabled(ActivationUnit::MailboxJobs) {
        let _mailbox_jobs_queue = env.queue(mailbox_scheduling::MAILBOX_JOBS_QUEUE_BINDING)?;
    }
    if capability_context.unit_enabled(ActivationUnit::MailboxAdmin) {
        let _mailbox_secret_resolver = env.service("MAILBOX_SECRET_RESOLVER")?;
    }
    let coordinator = env.durable_object(PROFILE_COORDINATOR_BINDING)?;
    let coordinator_id = coordinator.id_from_name(&coordinator_object_name(
        &ProfileId::parse("profile_binding_probe")
            .map_err(|error| worker::Error::RustError(error.to_string()))?,
    ))?;
    let _coordinator_stub = coordinator_id.get_stub()?;
    let notification_hubs = env.durable_object(realtime_notifications::NOTIFICATION_HUB_BINDING)?;
    let notification_tenant = TenantId::parse("tenant_binding_probe")
        .map_err(|error| worker::Error::RustError(error.to_string()))?;
    let notification_actor = ActorId::parse("actor_binding_probe")
        .map_err(|error| worker::Error::RustError(error.to_string()))?;
    let notification_hub_id =
        notification_hubs.id_from_name(&realtime_notifications::notification_hub_object_name(
            &notification_tenant,
            &notification_actor,
        ))?;
    let _coordinator_stub = notification_hub_id.get_stub()?;
    let _ = profile_objects;
    health_response()
}

#[cfg(test)]
mod tests {
    use super::{
        ControlPlaneQueueMessage, RuntimeSurface, profile_generation_successor_ingress,
        queue_surface,
    };
    use control_plane_contract::{RouteClass, classify_route};
    use profile_generation_successor_ingress::BridgeGenerationMachineOperation;
    use serde_json::json;
    use worker::Method;

    #[test]
    fn all_existing_bridge_generation_operations_reach_their_authorized_handlers() {
        // Worker::main classifies before calling dispatch_profile_coordinator.
        // Keep the outer allowlist exactly in sync with the existing handler,
        // so a 404 cannot silently block Save, CURRENT Restore or retirement.
        for (suffix, operation) in [
            (
                "generation-initialization",
                BridgeGenerationMachineOperation::Initialize,
            ),
            (
                "generation-successor/sealing-material",
                BridgeGenerationMachineOperation::SealingMaterial,
            ),
            (
                "generation-successor/upload-capability",
                BridgeGenerationMachineOperation::UploadCapability,
            ),
            (
                "generation-successor/commit",
                BridgeGenerationMachineOperation::Commit,
            ),
            (
                "generation-successor/observe",
                BridgeGenerationMachineOperation::Observe,
            ),
            (
                "generation-successor/retry-decision",
                BridgeGenerationMachineOperation::RetryDecision,
            ),
            (
                "generation-successor/local-unsynced/retry-decision",
                BridgeGenerationMachineOperation::LocalUnsyncedRetryDecision,
            ),
            (
                "generation-reopen/download-capability",
                BridgeGenerationMachineOperation::DownloadCapability,
            ),
            (
                "generation-reopen/opening-material",
                BridgeGenerationMachineOperation::OpeningMaterial,
            ),
            (
                "generation-successor/cold-current-retirement",
                BridgeGenerationMachineOperation::ColdCurrentRetirement,
            ),
            (
                "generation-successor/staging-legacy-retirement",
                BridgeGenerationMachineOperation::StagingLegacyRetirement,
            ),
        ] {
            let path = format!("/bridge/v1/tenants/tenant_01/profiles/profile_01/{suffix}");
            assert_eq!(
                classify_route("POST", &path),
                RouteClass::ProfileCoordinatorApi,
                "Worker entrypoint must not return 404 before authorization"
            );
            assert_eq!(
                profile_generation_successor_ingress::operation(&path, Method::Post),
                Some(operation),
                "the existing authenticated coordinator ingress must find its handler"
            );

            for (method, worker_method) in [
                ("GET", Method::Get),
                ("PUT", Method::Put),
                ("DELETE", Method::Delete),
            ] {
                assert_eq!(
                    classify_route(method, &path),
                    RouteClass::BridgeDeniedByDefault
                );
                assert_eq!(
                    profile_generation_successor_ingress::operation(&path, worker_method),
                    None
                );
            }
        }
    }

    #[test]
    fn obsolete_working_routes_have_no_executable_handler() {
        for suffix in [
            "generation-working-candidate/download-capability",
            "generation-working-candidate/opening-material",
            "generation-working-candidate/certify",
        ] {
            let path = format!("/bridge/v1/tenants/tenant_01/profiles/profile_01/{suffix}");
            assert_eq!(
                profile_generation_successor_ingress::operation(&path, Method::Post),
                None,
            );
        }
    }

    #[test]
    fn queue_messages_select_named_policy_surfaces() -> Result<(), Box<dyn std::error::Error>> {
        let integration_event = serde_json::from_value::<ControlPlaneQueueMessage>(json!({
            "envelope_version": 1,
            "event_id": "outbox_01JSURFACE",
            "tenant_id": "tenant_01JSURFACE",
            "aggregate_type": "client",
            "aggregate_id": "client_01JSURFACE",
            "aggregate_version": 1,
            "event_type": "client.created.v1",
            "event_version": 1,
            "payload_json": "{}",
            "occurred_at_ms": 42
        }))?;
        assert_eq!(
            queue_surface(&integration_event),
            RuntimeSurface::QueueIntegrationEvents
        );

        let mailbox_job = serde_json::from_value::<ControlPlaneQueueMessage>(json!({
            "envelope_version": 1,
            "tenant_id": "tenant_01JSURFACE",
            "actor_id": "actor_01JSURFACE",
            "binding_id": "mailbox_01JSURFACE",
            "job_id": "mailjob_01JSURFACE",
            "expected_job_version": 1,
            "due_at_ms": 42
        }))?;
        assert_eq!(
            queue_surface(&mailbox_job),
            RuntimeSurface::QueueMailboxJobs
        );
        Ok(())
    }
}
