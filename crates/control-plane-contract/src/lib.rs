#![forbid(unsafe_code)]

pub mod client_mail_send_api;
pub mod client_registry_api;
pub mod coordinator_api;
pub mod device_application_api;
pub mod generation_admission_api;
pub mod generation_initialization_api;
pub mod generation_reopen_api;
pub mod mailbox_api;
pub mod mailbox_client_association_api;
pub mod operator_query_api;
pub mod profile_generation_api;
pub mod profile_launch_api;
pub mod profile_relationship_api;
pub mod public_api;
pub mod resolver_service_auth;
mod routes;

pub const D1_CATALOG_BINDING: &str = "CATALOG_DB";
pub const R2_PROFILES_BINDING: &str = "PROFILE_OBJECTS";
pub const PROFILE_COORDINATOR_BINDING: &str = "PROFILE_COORDINATOR";
pub const STATIC_ASSETS_BINDING: &str = "ASSETS";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteClass {
    HealthApi,
    BindingProbeApi,
    AuthenticatedSessionApi,
    AuthenticatedTenantContextsApi,
    OwnerBootstrapApi,
    OwnerTransferApi,
    InvitationCollectionApi,
    InvitationAcceptApi,
    MembershipCollectionApi,
    MembershipStatusApi,
    DeviceBindingResourceApi,
    DeviceBindingRevokeApi,
    DeviceRegistrationApi,
    DeviceInstallerApi,
    DevicePairingCollectionApi,
    DevicePairingAuthorizationApi,
    DevicePairingCompletionApi,
    DeviceSessionChallengeApi,
    DeviceSessionCollectionApi,
    ClientCollectionApi,
    ClientResourceApi,
    ClientArchiveApi,
    ClientContactApi,
    ClientMergeApi,
    ClientHistoryApi,
    ClientGrantApi,
    ClientMailSearchApi,
    ClientMailMessageApi,
    ClientMailSendApi,
    ProfileCollectionApi,
    ProfileResourceApi,
    ProfileLaunchApi,
    ProfileAssignmentApi,
    ProfileGrantApi,
    ProfileCoordinatorApi,
    ProfileGenerationCollectionApi,
    ProfileGenerationResourceApi,
    ProfileGenerationVerifyApi,
    ProfileGenerationActivateApi,
    ProfileGenerationDeactivateApi,
    ProfileGenerationQuarantineApi,
    MailboxBindingCollectionApi,
    MailboxBindingResourceApi,
    MailboxBindingRevokeApi,
    MailboxBrowserExecutionBindApi,
    MailboxJobCollectionApi,
    MailboxJobResourceApi,
    MailboxJobRunApi,
    DeviceJobClaimableApi,
    DeviceJobClaimApi,
    DeviceJobHeartbeatApi,
    DeviceGenerationUploadCapabilityApi,
    DeviceGenerationCommitApi,
    DeviceJobOutcomeApi,
    NotificationEventCollectionApi,
    NotificationEventAckApi,
    NotificationReplayCollectionApi,
    NotificationOperationsApi,
    DynamicRouteNotFound,
    BridgeDeniedByDefault,
    StaticAssets,
}

#[must_use]
pub fn classify_route(method: &str, path: &str) -> RouteClass {
    routes::classify(method, path)
}

#[must_use]
pub(crate) fn is_dynamic_path(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/") || path == "/auth" || path.starts_with("/auth/")
}

#[must_use]
pub const fn is_authenticated_api(route: RouteClass) -> bool {
    !matches!(
        route,
        RouteClass::HealthApi
            | RouteClass::BindingProbeApi
            | RouteClass::DevicePairingCollectionApi
            | RouteClass::DeviceSessionChallengeApi
            | RouteClass::DynamicRouteNotFound
            | RouteClass::BridgeDeniedByDefault
            | RouteClass::StaticAssets
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HealthPayload {
    pub status: &'static str,
    pub contract_version: &'static str,
}

#[must_use]
pub const fn health_payload() -> HealthPayload {
    HealthPayload {
        status: "ok",
        contract_version: "v1",
    }
}

#[cfg(test)]
mod tests {
    use super::{RouteClass, classify_route, health_payload, is_authenticated_api};

    #[test]
    fn preserves_foundation_routes() {
        assert_eq!(
            classify_route("GET", "/api/v1/health"),
            RouteClass::HealthApi
        );
        assert_eq!(
            classify_route("GET", "/api/v1/bindings"),
            RouteClass::BindingProbeApi
        );
        assert_eq!(
            classify_route("GET", "/bridge/claim/code"),
            RouteClass::BridgeDeniedByDefault
        );
        assert_eq!(classify_route("GET", "/profiles"), RouteClass::StaticAssets);
    }

    #[test]
    fn dynamic_namespaces_fail_closed_for_unknown_versions_routes_and_methods() {
        for (method, path, expected) in [
            ("POST", "/api/v1/health", RouteClass::DynamicRouteNotFound),
            ("GET", "/api/v2/health", RouteClass::DynamicRouteNotFound),
            ("GET", "/api/v1/unknown", RouteClass::DynamicRouteNotFound),
            ("GET", "/api", RouteClass::DynamicRouteNotFound),
            (
                "POST",
                "/auth/v2/callback",
                RouteClass::DynamicRouteNotFound,
            ),
            ("GET", "/auth/unknown", RouteClass::DynamicRouteNotFound),
            ("GET", "/bridge", RouteClass::BridgeDeniedByDefault),
            (
                "POST",
                "/bridge/v2/claim",
                RouteClass::BridgeDeniedByDefault,
            ),
            (
                "DELETE",
                "/bridge/unknown",
                RouteClass::BridgeDeniedByDefault,
            ),
        ] {
            let route = classify_route(method, path);
            assert_eq!(route, expected, "unexpected route for {method} {path}");
            assert!(!is_authenticated_api(route));
            assert_ne!(route, RouteClass::StaticAssets);
        }
    }

    #[test]
    fn identity_client_profile_and_coordinator_routes_are_versioned_and_authenticated() {
        let routes = [
            (
                "GET",
                "/api/v1/session",
                RouteClass::AuthenticatedSessionApi,
            ),
            (
                "POST",
                "/api/v1/session/organization",
                RouteClass::OwnerBootstrapApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/owner/transfer",
                RouteClass::OwnerTransferApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/invitations",
                RouteClass::InvitationCollectionApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/invitations/invitation_01/accept",
                RouteClass::InvitationAcceptApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/members",
                RouteClass::MembershipCollectionApi,
            ),
            (
                "PUT",
                "/api/v1/tenants/tenant_01/members/actor_01/status",
                RouteClass::MembershipStatusApi,
            ),
            (
                "PUT",
                "/api/v1/tenants/tenant_01/members/actor_01/device-binding",
                RouteClass::DeviceBindingResourceApi,
            ),
            (
                "DELETE",
                "/api/v1/tenants/tenant_01/members/actor_01/device-binding",
                RouteClass::DeviceBindingRevokeApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/clients",
                RouteClass::ClientCollectionApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/clients",
                RouteClass::ClientCollectionApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/clients/client_01",
                RouteClass::ClientResourceApi,
            ),
            (
                "PATCH",
                "/api/v1/tenants/tenant_01/clients/client_01",
                RouteClass::ClientResourceApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/clients/client_01/archive",
                RouteClass::ClientArchiveApi,
            ),
            (
                "PUT",
                "/api/v1/tenants/tenant_01/clients/client_01/contacts/contact_01",
                RouteClass::ClientContactApi,
            ),
            (
                "DELETE",
                "/api/v1/tenants/tenant_01/clients/client_01/contacts/contact_01",
                RouteClass::ClientContactApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/clients/client_01/merge",
                RouteClass::ClientMergeApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/clients/client_01/history",
                RouteClass::ClientHistoryApi,
            ),
            (
                "DELETE",
                "/api/v1/tenants/tenant_01/clients/client_01/grants/actor_01",
                RouteClass::ClientGrantApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/clients/client_01/profiles",
                RouteClass::ProfileCollectionApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/profiles",
                RouteClass::ProfileCollectionApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/profiles",
                RouteClass::ProfileCollectionApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/profiles/profile_01",
                RouteClass::ProfileResourceApi,
            ),
            (
                "PATCH",
                "/api/v1/tenants/tenant_01/profiles/profile_01",
                RouteClass::ProfileResourceApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/profiles/profile_01/launch",
                RouteClass::ProfileLaunchApi,
            ),
            (
                "PUT",
                "/api/v1/tenants/tenant_01/profiles/profile_01/assignment",
                RouteClass::ProfileAssignmentApi,
            ),
            (
                "DELETE",
                "/api/v1/tenants/tenant_01/profiles/profile_01/assignment",
                RouteClass::ProfileAssignmentApi,
            ),
            (
                "PUT",
                "/api/v1/tenants/tenant_01/profiles/profile_01/grants/actor_01",
                RouteClass::ProfileGrantApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/profiles/profile_01/coordinator",
                RouteClass::ProfileCoordinatorApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/profiles/profile_01/coordinator",
                RouteClass::ProfileCoordinatorApi,
            ),
        ];

        for (method, path, expected) in routes {
            let actual = classify_route(method, path);
            assert_eq!(actual, expected);
            assert!(is_authenticated_api(actual));
        }
    }

    #[test]
    fn device_application_routes_are_exact_and_keep_bootstrap_surfaces_unauthenticated() {
        let cases = [
            (
                "/api/v1/tenants/tenant_01/device-pairings/requests",
                RouteClass::DevicePairingCollectionApi,
                false,
            ),
            (
                "/api/v1/tenants/tenant_01/device-pairings/authorizations",
                RouteClass::DevicePairingAuthorizationApi,
                true,
            ),
            (
                "/api/v1/tenants/tenant_01/device-pairings/completions",
                RouteClass::DevicePairingCompletionApi,
                true,
            ),
            (
                "/api/v1/tenants/tenant_01/devices/device_01JPAIR/session-challenges",
                RouteClass::DeviceSessionChallengeApi,
                false,
            ),
            (
                "/api/v1/tenants/tenant_01/devices/device_01JPAIR/sessions",
                RouteClass::DeviceSessionCollectionApi,
                true,
            ),
        ];
        for (path, expected, authenticated) in cases {
            let actual = classify_route("POST", path);
            assert_eq!(actual, expected);
            assert_eq!(is_authenticated_api(actual), authenticated);
            for method in ["GET", "PUT", "DELETE"] {
                assert_eq!(
                    classify_route(method, path),
                    RouteClass::DynamicRouteNotFound
                );
            }
        }
    }

    #[test]
    fn generation_routes_are_specific_and_authenticated() {
        let routes = [
            (
                "POST",
                "/api/v1/tenants/tenant_01/profiles/profile_01/generations",
                RouteClass::ProfileGenerationCollectionApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/profiles/profile_01/generations/generation_01",
                RouteClass::ProfileGenerationResourceApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/profiles/profile_01/generations/generation_01/verify",
                RouteClass::ProfileGenerationVerifyApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/profiles/profile_01/generations/generation_01/activate",
                RouteClass::ProfileGenerationActivateApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/profiles/profile_01/generations/generation_01/deactivate",
                RouteClass::ProfileGenerationDeactivateApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/profiles/profile_01/generations/generation_01/quarantine",
                RouteClass::ProfileGenerationQuarantineApi,
            ),
        ];
        for (method, path, expected) in routes {
            let actual = classify_route(method, path);
            assert_eq!(actual, expected);
            assert!(is_authenticated_api(actual));
        }
    }

    #[test]
    fn mailbox_routes_are_specific_and_authenticated() {
        let routes = [
            (
                "POST",
                "/api/v1/tenants/tenant_01/mailboxes",
                RouteClass::MailboxBindingCollectionApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/mailboxes",
                RouteClass::MailboxBindingCollectionApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/mailboxes/mailbox_01",
                RouteClass::MailboxBindingResourceApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/mailboxes/mailbox_01/revoke",
                RouteClass::MailboxBindingRevokeApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/mailboxes/mailbox_01/browser-execution",
                RouteClass::MailboxBrowserExecutionBindApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/mailboxes/mailbox_01/jobs",
                RouteClass::MailboxJobCollectionApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/mailboxes/mailbox_01/jobs/mailjob_01",
                RouteClass::MailboxJobResourceApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/mailboxes/mailbox_01/jobs/mailjob_01/run",
                RouteClass::MailboxJobRunApi,
            ),
        ];
        for (method, path, expected) in routes {
            let actual = classify_route(method, path);
            assert_eq!(actual, expected);
            assert!(is_authenticated_api(actual));
        }
    }

    #[test]
    fn device_job_routes_are_specific_authenticated_and_fail_closed() {
        let routes = [
            (
                "GET",
                "/api/v1/tenants/tenant_01/device-jobs/claimable",
                RouteClass::DeviceJobClaimableApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/device-jobs/devjob_01/claim",
                RouteClass::DeviceJobClaimApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/device-jobs/devjob_01/heartbeat",
                RouteClass::DeviceJobHeartbeatApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/device-jobs/devjob_01/generation-upload-capability",
                RouteClass::DeviceGenerationUploadCapabilityApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/device-jobs/devjob_01/generation-commit",
                RouteClass::DeviceGenerationCommitApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/device-jobs/devjob_01/outcome",
                RouteClass::DeviceJobOutcomeApi,
            ),
        ];
        for (method, path, expected) in routes {
            let actual = classify_route(method, path);
            assert_eq!(actual, expected);
            assert!(is_authenticated_api(actual));
        }
        for (method, path) in [
            ("POST", "/api/v1/tenants/tenant_01/device-jobs/claimable"),
            (
                "GET",
                "/api/v1/tenants/tenant_01/device-jobs/devjob_01/claim",
            ),
            (
                "PUT",
                "/api/v1/tenants/tenant_01/device-jobs/devjob_01/heartbeat",
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/device-jobs/devjob_01/generation-upload-capability",
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/device-jobs/devjob_01/generation-commit",
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/device-jobs/devjob_01/outcome",
            ),
        ] {
            assert_eq!(
                classify_route(method, path),
                RouteClass::DynamicRouteNotFound
            );
        }
    }

    #[test]
    fn notification_routes_are_specific_authenticated_and_fail_closed() {
        let routes = [
            (
                "GET",
                "/api/v1/tenants/tenant_01/notifications/events",
                RouteClass::NotificationEventCollectionApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/notifications/events/ack",
                RouteClass::NotificationEventAckApi,
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/notifications/replays",
                RouteClass::NotificationReplayCollectionApi,
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/notifications/operations",
                RouteClass::NotificationOperationsApi,
            ),
        ];
        for (method, path, expected) in routes {
            let actual = classify_route(method, path);
            assert_eq!(actual, expected);
            assert!(is_authenticated_api(actual));
        }
        for (method, path) in [
            ("POST", "/api/v1/tenants/tenant_01/notifications/events"),
            ("GET", "/api/v1/tenants/tenant_01/notifications/replays"),
            ("POST", "/api/v1/tenants/tenant_01/notifications/operations"),
        ] {
            assert_eq!(
                classify_route(method, path),
                RouteClass::DynamicRouteNotFound
            );
        }
    }

    #[test]
    fn versioned_resource_wrong_methods_never_fall_back_to_static_assets() {
        for (method, path) in [
            (
                "GET",
                "/api/v1/tenants/tenant_01/profiles/profile_01/generations",
            ),
            (
                "DELETE",
                "/api/v1/tenants/tenant_01/profiles/profile_01/generations/generation_01",
            ),
            (
                "PUT",
                "/api/v1/tenants/tenant_01/profiles/profile_01/generations/generation_01/verify",
            ),
            (
                "DELETE",
                "/api/v1/tenants/tenant_01/profiles/profile_01/generations/generation_01/deactivate",
            ),
            ("PUT", "/api/v1/tenants/tenant_01/clients/client_01/archive"),
            ("GET", "/api/v1/tenants/tenant_01/clients/client_01/merge"),
            (
                "POST",
                "/api/v1/tenants/tenant_01/clients/client_01/history",
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/clients/client_01/contacts/contact_01",
            ),
            ("DELETE", "/api/v1/tenants/tenant_01/mailboxes/mailbox_01"),
            (
                "GET",
                "/api/v1/tenants/tenant_01/mailboxes/mailbox_01/browser-execution",
            ),
            (
                "PUT",
                "/api/v1/tenants/tenant_01/mailboxes/mailbox_01/jobs/mailjob_01/run",
            ),
            ("DELETE", "/api/v1/tenants/tenant_01/notifications/events"),
            (
                "GET",
                "/api/v1/tenants/tenant_01/profiles/profile_01/launch",
            ),
            (
                "POST",
                "/api/v1/tenants/tenant_01/members/actor_01/device-binding",
            ),
            (
                "GET",
                "/api/v1/tenants/tenant_01/members/actor_01/device-binding",
            ),
        ] {
            assert_eq!(
                classify_route(method, path),
                RouteClass::DynamicRouteNotFound
            );
        }
    }

    #[test]
    fn coordinator_wrong_method_never_falls_back_to_static_assets() {
        assert_eq!(
            classify_route(
                "DELETE",
                "/api/v1/tenants/tenant_01/profiles/profile_01/coordinator"
            ),
            RouteClass::DynamicRouteNotFound
        );
    }

    #[test]
    fn health_payload_is_contract_versioned() {
        let payload = health_payload();
        assert_eq!(payload.status, "ok");
        assert_eq!(payload.contract_version, "v1");
    }
}
