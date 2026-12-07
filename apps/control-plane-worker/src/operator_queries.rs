use crate::access_session::{
    correlation_hint, membership_role as request_membership_role, neutral_not_found, problem,
    resolve_active_request_actor,
};
use crate::composition::{client_application, query_repository};
use application_ports::query_mailboxes::{MailboxBindingStatus, MailboxProvider};
use application_ports::query_profiles::ProfileStatus;
use application_ports::query_profiles::{ProfileDirectoryFilter, ProfileDirectoryStatus};
use application_ports::{QueryCursor, QueryPageRequest, QueryPageSize};
use control_plane_contract::RouteClass;
use control_plane_contract::operator_query_api::{
    MailboxListItemDto, MailboxListPageDto, MemberListItemDto, MemberListPageDto,
    ProfileListItemDto, ProfileListPageDto,
};
use identity_access_domain::{MembershipRole, MembershipStatus};
use profile_platform_primitives::ClientId;
use use_cases_clients::clients::{ClientOperationError, get_visible_client};
use use_cases_query::{
    QueryApplicationError, list_client_profiles, list_mailboxes, list_members, list_profiles,
};
use worker::{Env, Method, Request, Response, Result};

const DEFAULT_PAGE_SIZE: u16 = 50;

pub async fn dispatch(route: RouteClass, request: &Request, env: &Env) -> Result<Response> {
    if request.method() != Method::Get {
        return neutral_not_found(&correlation_hint(request));
    }
    let path = request.path();
    let segments: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let tenant_id = segments.get(3).copied().unwrap_or_default();
    let Some(actor) = resolve_active_request_actor(request, env, Some(tenant_id)).await? else {
        return neutral_not_found(&correlation_hint(request));
    };
    let profile_directory = matches!(route, RouteClass::ProfileCollectionApi)
        && matches!(client_scope_for_profile_route(&segments), Ok(None));
    let member_directory = matches!(route, RouteClass::MembershipCollectionApi);
    let (page, filter, member_versions) =
        match page_request(request, profile_directory, member_directory) {
            Ok(value) => value,
            Err(()) => {
                return problem(
                    actor.actor().correlation_id().as_str(),
                    400,
                    "invalid_request",
                    "Invalid Request",
                );
            }
        };
    let repository = query_repository(env)?;

    match route {
        RouteClass::ProfileCollectionApi => {
            let result = match client_scope_for_profile_route(&segments) {
                Ok(None) => {
                    list_profiles(actor.actor(), &repository, &repository, &page, &filter).await
                }
                Ok(Some(client_id)) => {
                    let clients = client_application(env)?;
                    match get_visible_client(
                        actor.actor(),
                        request_membership_role(&actor),
                        &clients,
                        &client_id,
                    )
                    .await
                    {
                        Ok(_) => {}
                        Err(ClientOperationError::NotFound) => {
                            return neutral_not_found(actor.actor().correlation_id().as_str());
                        }
                        Err(error) => {
                            return client_visibility_failure(
                                actor.actor().correlation_id().as_str(),
                                error,
                            );
                        }
                    }
                    list_client_profiles(actor.actor(), &repository, &repository, &client_id, &page)
                        .await
                }
                Err(()) => {
                    return neutral_not_found(actor.actor().correlation_id().as_str());
                }
            };
            match result {
                Ok(page) => Response::from_json(&ProfileListPageDto {
                    profiles: page
                        .items()
                        .iter()
                        .map(|profile| ProfileListItemDto {
                            profile_id: profile.profile_id().as_str().to_owned(),
                            display_name: profile.display_name().to_owned(),
                            status: profile_status(profile.status()).to_owned(),
                            version: profile.version().value(),
                            metadata_version: profile.metadata_version().value(),
                            linked_client_id: profile
                                .linked_client_id()
                                .map(|value| value.as_str().to_owned()),
                            linked_client_name: profile.linked_client_name().map(str::to_owned),
                            active_generation_id: profile
                                .active_generation_id()
                                .map(|value| value.as_str().to_owned()),
                            can_operate: profile.can_operate(),
                        })
                        .collect(),
                    next_cursor: page.next_cursor().map(|value| value.as_str().to_owned()),
                }),
                Err(error) => query_failure(actor.actor().correlation_id().as_str(), error),
            }
        }
        RouteClass::MembershipCollectionApi => {
            let result = list_members(actor.actor(), &repository, &repository, &page).await;
            match result {
                Ok(page) => Response::from_json(&MemberListPageDto {
                    members: page
                        .items()
                        .iter()
                        .map(|member| MemberListItemDto {
                            actor_id: member.actor_id().as_str().to_owned(),
                            role: membership_role(member.role()).to_owned(),
                            status: membership_status(member.status()).to_owned(),
                            version: if member_versions {
                                member.version().map(|version| version.value())
                            } else {
                                None
                            },
                        })
                        .collect(),
                    next_cursor: page.next_cursor().map(|value| value.as_str().to_owned()),
                }),
                Err(error) => query_failure(actor.actor().correlation_id().as_str(), error),
            }
        }
        RouteClass::MailboxBindingCollectionApi => {
            let result = list_mailboxes(actor.actor(), &repository, &repository, &page).await;
            match result {
                Ok(page) => Response::from_json(&MailboxListPageDto {
                    mailboxes: page
                        .items()
                        .iter()
                        .map(|mailbox| MailboxListItemDto {
                            binding_id: mailbox.binding_id().as_str().to_owned(),
                            provider: mailbox_provider(mailbox.provider()).to_owned(),
                            status: mailbox_status(mailbox.status()).to_owned(),
                            version: mailbox.version().value(),
                        })
                        .collect(),
                    next_cursor: page.next_cursor().map(|value| value.as_str().to_owned()),
                }),
                Err(error) => query_failure(actor.actor().correlation_id().as_str(), error),
            }
        }
        _ => neutral_not_found(actor.actor().correlation_id().as_str()),
    }
}

fn client_scope_for_profile_route(segments: &[&str]) -> Result<Option<ClientId>, ()> {
    match segments {
        ["api", "v1", "tenants", _, "profiles"] => Ok(None),
        ["api", "v1", "tenants", _, "clients", client_id, "profiles"] => {
            ClientId::parse(*client_id).map(Some).map_err(|_| ())
        }
        _ => Err(()),
    }
}

fn page_request(
    request: &Request,
    profile_directory: bool,
    member_directory: bool,
) -> Result<(QueryPageRequest, ProfileDirectoryFilter, bool), ()> {
    let url = request.url().map_err(|_| ())?;
    let mut limit = DEFAULT_PAGE_SIZE;
    let mut cursor = None;
    let mut search = None;
    let mut status = None;
    let mut member_versions = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "limit" => {
                limit = value.parse::<u16>().map_err(|_| ())?;
            }
            "cursor" => {
                if cursor.is_some() {
                    return Err(());
                }
                cursor = Some(QueryCursor::parse(value.into_owned()).map_err(|_| ())?);
            }
            "search" if profile_directory => {
                if search.is_some() {
                    return Err(());
                }
                search = Some(value.into_owned());
            }
            "status" if profile_directory => {
                if status.is_some() {
                    return Err(());
                }
                status = Some(value.into_owned());
            }
            "includeVersion" if member_directory && member_versions.is_none() => {
                member_versions = Some(value.parse::<bool>().map_err(|_| ())?);
            }
            _ => return Err(()),
        }
    }
    let limit = QueryPageSize::new(limit).map_err(|_| ())?;
    let status = ProfileDirectoryStatus::parse(status.as_deref()).map_err(|_| ())?;
    let filter = ProfileDirectoryFilter::new(search.as_deref(), status).map_err(|_| ())?;
    Ok((
        QueryPageRequest::new(limit, cursor),
        filter,
        member_versions.unwrap_or(false),
    ))
}

fn client_visibility_failure(
    correlation_id: &str,
    error: ClientOperationError,
) -> Result<Response> {
    match error {
        ClientOperationError::NotFound => neutral_not_found(correlation_id),
        ClientOperationError::InvalidRequest => {
            problem(correlation_id, 400, "invalid_request", "Invalid Request")
        }
        ClientOperationError::Conflict => problem(correlation_id, 409, "conflict", "Conflict"),
        ClientOperationError::IntegrityFailure => problem(
            correlation_id,
            500,
            "integrity_failure",
            "Integrity Failure",
        ),
        ClientOperationError::InternalFailure => {
            problem(correlation_id, 500, "internal_failure", "Internal Failure")
        }
        ClientOperationError::DependencyUnavailable => problem(
            correlation_id,
            503,
            "dependency_unavailable",
            "Dependency Unavailable",
        ),
    }
}

fn query_failure(correlation_id: &str, error: QueryApplicationError) -> Result<Response> {
    match error {
        QueryApplicationError::InvalidInput => {
            problem(correlation_id, 400, "invalid_request", "Invalid Request")
        }
        QueryApplicationError::IntegrityFailure => problem(
            correlation_id,
            500,
            "integrity_failure",
            "Integrity Failure",
        ),
        QueryApplicationError::DependencyUnavailable => problem(
            correlation_id,
            503,
            "dependency_unavailable",
            "Dependency Unavailable",
        ),
    }
}

const fn profile_status(status: ProfileStatus) -> &'static str {
    match status {
        ProfileStatus::Draft => "DRAFT",
        ProfileStatus::Quarantined => "QUARANTINED",
        ProfileStatus::Ready => "READY",
        ProfileStatus::InUse => "IN_USE",
        ProfileStatus::DirtyLocal => "DIRTY_LOCAL",
        ProfileStatus::Syncing => "SYNCING",
        ProfileStatus::Suspended => "SUSPENDED",
        ProfileStatus::Deleting => "DELETING",
        ProfileStatus::Deleted => "DELETED",
    }
}

const fn membership_role(role: MembershipRole) -> &'static str {
    match role {
        MembershipRole::TenantOwner => "TENANT_OWNER",
        MembershipRole::Member => "MEMBER",
    }
}

const fn membership_status(status: MembershipStatus) -> &'static str {
    match status {
        MembershipStatus::Active => "ACTIVE",
        MembershipStatus::Suspended => "SUSPENDED",
        MembershipStatus::Revoked => "REVOKED",
    }
}

const fn mailbox_provider(provider: MailboxProvider) -> &'static str {
    provider.storage_value()
}

const fn mailbox_status(status: MailboxBindingStatus) -> &'static str {
    status.storage_value()
}

#[cfg(test)]
mod tests {
    use super::{
        client_scope_for_profile_route, mailbox_provider, mailbox_status, membership_role,
        membership_status, profile_status,
    };
    use application_ports::query_mailboxes::{MailboxBindingStatus, MailboxProvider};
    use application_ports::query_profiles::ProfileStatus;
    use identity_access_domain::{MembershipRole, MembershipStatus};

    #[test]
    fn public_query_enums_use_canonical_wire_values() {
        assert_eq!(profile_status(ProfileStatus::DirtyLocal), "DIRTY_LOCAL");
        assert_eq!(membership_role(MembershipRole::TenantOwner), "TENANT_OWNER");
        assert_eq!(membership_status(MembershipStatus::Revoked), "REVOKED");
        assert_eq!(
            mailbox_provider(MailboxProvider::BrowserFallback),
            "BROWSER_FALLBACK"
        );
        assert_eq!(
            mailbox_status(MailboxBindingStatus::AuthRequired),
            "AUTH_REQUIRED"
        );
    }

    #[test]
    fn profile_collection_route_scope_is_explicit() {
        let global = ["api", "v1", "tenants", "tenant_01", "profiles"];
        assert_eq!(client_scope_for_profile_route(&global), Ok(None));

        let nested = [
            "api",
            "v1",
            "tenants",
            "tenant_01",
            "clients",
            "client_01JPROFILEQUERY",
            "profiles",
        ];
        let client_id = client_scope_for_profile_route(&nested)
            .expect("nested profile route")
            .expect("client scope");
        assert_eq!(client_id.as_str(), "client_01JPROFILEQUERY");

        let unrelated = ["api", "v1", "tenants", "tenant_01", "members"];
        assert_eq!(client_scope_for_profile_route(&unrelated), Err(()));
    }
}
