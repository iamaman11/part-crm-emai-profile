mod client_mail;
mod clients;
mod devices;
mod foundation;
mod generations;
mod identity;
mod mailboxes;
mod notifications;
mod profiles;

use crate::{
    RouteClass, is_dynamic_path, profile_launch_api::BRIDGE_PROFILE_LAUNCH_REDEMPTION_PATH,
};

#[must_use]
pub(super) fn classify(method: &str, path: &str) -> RouteClass {
    if method == "POST" && path == BRIDGE_PROFILE_LAUNCH_REDEMPTION_PATH {
        return RouteClass::ProfileLaunchApi;
    }
    if bridge_profile_coordinator_route(method, path)
        || bridge_profile_generation_machine_route(method, path)
    {
        return RouteClass::ProfileCoordinatorApi;
    }
    if is_bridge_namespace(path) {
        return RouteClass::BridgeDeniedByDefault;
    }

    if let Some(route) = foundation::classify(method, path) {
        return route;
    }

    let segments: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let segments = segments.as_slice();

    if let Some(route) = identity::classify(method, segments) {
        return route;
    }
    if let Some(route) = client_mail::classify(method, segments) {
        return route;
    }
    if let Some(route) = clients::classify(method, segments) {
        return route;
    }
    if let Some(route) = generations::classify(method, segments) {
        return route;
    }
    if let Some(route) = profiles::classify(method, segments) {
        return route;
    }
    if let Some(route) = mailboxes::classify(method, segments) {
        return route;
    }
    if let Some(route) = devices::classify(method, segments) {
        return route;
    }
    if let Some(route) = notifications::classify(method, segments) {
        return route;
    }

    if is_dynamic_path(path) {
        RouteClass::DynamicRouteNotFound
    } else {
        RouteClass::StaticAssets
    }
}

#[must_use]
fn bridge_profile_coordinator_route(method: &str, path: &str) -> bool {
    if !matches!(method, "GET" | "POST") {
        return false;
    }
    let segments: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    matches!(
        segments.as_slice(),
        ["bridge", "v1", "tenants", _, "profiles", _, "coordinator"]
    ) || (method == "GET"
        && matches!(
            segments.as_slice(),
            [
                "bridge",
                "v1",
                "tenants",
                _,
                "profiles",
                _,
                "delete-readback" | "local-copy-readback" | "open-readback"
            ]
        ))
        || (method == "POST"
            && matches!(
                segments.as_slice(),
                ["bridge", "v1", "tenants", _, "profiles", _, "draft-open"]
                    | ["bridge", "v1", "tenants", _, "profile-cleanup"]
            ))
}

#[must_use]
fn bridge_profile_generation_machine_route(method: &str, path: &str) -> bool {
    if method != "POST" {
        return false;
    }
    let segments: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    matches!(
        segments.as_slice(),
        [
            "bridge",
            "v1",
            "tenants",
            _,
            "profiles",
            _,
            "generation-initialization"
        ] | [
            "bridge",
            "v1",
            "tenants",
            _,
            "profiles",
            _,
            "generation-successor",
            "upload-capability"
                | "write-admission"
                | "commit"
                | "observe"
                | "retry-decision"
                | "cold-current-retirement"
                | "staging-legacy-retirement"
        ] | [
            "bridge",
            "v1",
            "tenants",
            _,
            "profiles",
            _,
            "generation-successor",
            "local-unsynced",
            "retry-decision"
        ] | [
            "bridge",
            "v1",
            "tenants",
            _,
            "profiles",
            _,
            "generation-reopen",
            "download-capability"
        ]
    )
}

#[must_use]
fn is_bridge_namespace(path: &str) -> bool {
    path == "/bridge" || path.starts_with("/bridge/")
}

#[cfg(test)]
mod tests {
    use super::classify;
    use crate::{RouteClass, profile_launch_api::BRIDGE_PROFILE_LAUNCH_REDEMPTION_PATH};

    #[test]
    fn only_exact_post_profile_launch_redemption_escapes_bridge_deny_default() {
        assert_eq!(
            classify("POST", BRIDGE_PROFILE_LAUNCH_REDEMPTION_PATH),
            RouteClass::ProfileLaunchApi
        );
        for (method, path) in [
            ("GET", BRIDGE_PROFILE_LAUNCH_REDEMPTION_PATH),
            ("PUT", BRIDGE_PROFILE_LAUNCH_REDEMPTION_PATH),
            ("POST", "/bridge/v2/profile-launch/redemptions"),
            ("POST", "/bridge/v1/profile-launch/redemptions/extra"),
            ("POST", "/bridge/v1/profile-launch"),
        ] {
            assert_eq!(classify(method, path), RouteClass::BridgeDeniedByDefault);
        }
    }

    #[test]
    fn only_exact_bridge_profile_coordinator_surface_escapes_deny_default() {
        let path = "/bridge/v1/tenants/tenant_01/profiles/profile_01/coordinator";
        assert_eq!(classify("GET", path), RouteClass::ProfileCoordinatorApi);
        assert_eq!(classify("POST", path), RouteClass::ProfileCoordinatorApi);
        for (method, invalid) in [
            ("DELETE", path),
            ("PUT", path),
            (
                "GET",
                "/bridge/v2/tenants/tenant_01/profiles/profile_01/coordinator",
            ),
            (
                "GET",
                "/bridge/v1/tenants/tenant_01/profiles/profile_01/coordinator/extra",
            ),
            ("GET", "/bridge/v1/tenants/tenant_01/profiles/coordinator"),
        ] {
            assert_eq!(classify(method, invalid), RouteClass::BridgeDeniedByDefault);
        }
    }

    #[test]
    fn cleanup_discovery_is_machine_only() {
        let path = "/bridge/v1/tenants/tenant_01/profile-cleanup";
        assert_eq!(classify("POST", path), RouteClass::ProfileCoordinatorApi);
        for method in ["GET", "DELETE", "PUT"] {
            assert_eq!(classify(method, path), RouteClass::BridgeDeniedByDefault);
        }
        assert_eq!(
            classify("POST", &format!("{path}/extra")),
            RouteClass::BridgeDeniedByDefault
        );
    }

    #[test]
    fn only_machine_delete_readback_get_is_routed() {
        for path in [
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/delete-readback",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/local-copy-readback",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/open-readback",
        ] {
            assert_eq!(classify("GET", path), RouteClass::ProfileCoordinatorApi);
            for method in ["POST", "DELETE", "PUT"] {
                assert_eq!(classify(method, path), RouteClass::BridgeDeniedByDefault);
            }
            assert_eq!(
                classify("GET", &(path.to_owned() + "/extra")),
                RouteClass::BridgeDeniedByDefault
            );
        }
    }

    #[test]
    fn only_exact_machine_draft_open_post_is_routed() {
        let path = "/bridge/v1/tenants/tenant_01/profiles/profile_01/draft-open";
        assert_eq!(classify("POST", path), RouteClass::ProfileCoordinatorApi);
        for method in ["GET", "DELETE", "PUT"] {
            assert_eq!(classify(method, path), RouteClass::BridgeDeniedByDefault);
        }
        assert_eq!(
            classify("POST", &(path.to_owned() + "/extra")),
            RouteClass::BridgeDeniedByDefault
        );
    }

    #[test]
    fn only_exact_bridge_profile_generation_machine_posts_escape_deny_default() {
        for path in [
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/upload-capability",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/write-admission",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/commit",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/observe",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/retry-decision",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/local-unsynced/retry-decision",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-reopen/download-capability",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/cold-current-retirement",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/staging-legacy-retirement",
        ] {
            assert_eq!(classify("POST", path), RouteClass::ProfileCoordinatorApi);
            for method in ["GET", "PUT", "DELETE"] {
                assert_eq!(classify(method, path), RouteClass::BridgeDeniedByDefault);
            }
        }
        for invalid in [
            "/bridge/v2/tenants/tenant_01/profiles/profile_01/generation-successor/commit",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/verify",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/commit/extra",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/retry-decision/extra",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/local-unsynced/retry-decision/extra",
            "/bridge/v2/tenants/tenant_01/profiles/profile_01/generation-successor/retry-decision",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/local-unsynced/commit",
            "/bridge/v1/tenants/tenant_01/profiles/generation-successor/commit",
            "/bridge/v2/tenants/tenant_01/profiles/profile_01/generation-reopen/download-capability",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-reopen/download-capability/extra",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-reopen/opening-material",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-reopen/opening-material/extra",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/sealing-material",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-working-candidate/download-capability",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-working-candidate/opening-material",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-working-candidate/certify",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-working-candidate/download-capability/extra",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/cold-current-retirement/extra",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-successor/staging-legacy-retirement/extra",
            "/bridge/v2/tenants/tenant_01/profiles/profile_01/generation-working-candidate/certify",
            "/bridge/v1/tenants/tenant_01/profiles/profile_01/generation-working-candidate/commit",
        ] {
            assert_eq!(classify("POST", invalid), RouteClass::BridgeDeniedByDefault);
        }
    }
}
