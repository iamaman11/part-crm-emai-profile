use crate::d1_literal_search::literal_search_pattern;
use application_ports::query::{
    QueryAuthorizationPort, QueryCapability, QueryCursor, QueryPage, QueryPageRequest,
    QueryPortError, QueryPortErrorClass,
};
use application_ports::query_clients::{ClientReadModelPort, ClientReadProjection};
use application_ports::query_mailboxes::{MailboxReadModelPort, MailboxReadProjection};
use application_ports::query_members::{MemberReadModelPort, MemberReadProjection};
use application_ports::query_profiles::{
    ClientProfileReadModelPort, ProfileDirectoryFilter, ProfileReadModelPort, ProfileReadProjection,
};
use client_domain::{ClientKind, ClientStatus};
use identity_access_domain::{MembershipRole, MembershipStatus};
use mailbox_domain::{MailboxBindingStatus, MailboxProvider};
use profile_domain::ProfileStatus;
use profile_platform_primitives::{
    ActorContext, ActorId, AggregateVersion, ClientId, GenerationId, MailboxBindingId, ProfileId,
};
use serde::Deserialize;
use worker::d1::D1Database;
use worker::query;

const CLIENT_CURSOR_PREFIX: &str = "clients:";
const PROFILE_CURSOR_PREFIX: &str = "profiles:";
const PROFILE_DIRECTORY_CURSOR_PREFIX: &str = "profile-directory-v2:";
// workers-rs query! binds i64 via serde-wasm-bindgen's JS Number serializer.
// Values above Number.MAX_SAFE_INTEGER fail before the D1 query is dispatched.
const MAX_D1_JS_INTEGER: i64 = 9_007_199_254_740_991;
const MEMBER_CURSOR_PREFIX: &str = "members:";
const MAILBOX_CURSOR_PREFIX: &str = "mailboxes:";

pub struct D1QueryRepository {
    database: D1Database,
}

impl D1QueryRepository {
    #[must_use]
    pub const fn new(database: D1Database) -> Self {
        Self { database }
    }

    async fn active_membership_role(
        &self,
        actor: &ActorContext,
    ) -> Result<Option<MembershipRole>, QueryPortError> {
        let role = query!(
            &self.database,
            r#"
            SELECT role
            FROM memberships
            WHERE tenant_id = ?
              AND actor_id = ?
              AND status = 'ACTIVE'
            "#,
            actor.tenant_scope().tenant_id().as_str(),
            actor.actor_id().as_str(),
        )
        .map_err(dependency_error)?
        .first::<String>(Some("role"))
        .await
        .map_err(dependency_error)?;

        role.map(|value| membership_role(&value)).transpose()
    }
}

impl QueryAuthorizationPort for D1QueryRepository {
    async fn is_query_authorized(
        &self,
        actor: &ActorContext,
        capability: QueryCapability,
    ) -> Result<bool, QueryPortError> {
        let Some(role) = self.active_membership_role(actor).await? else {
            return Ok(false);
        };
        Ok(match capability {
            QueryCapability::Clients
            | QueryCapability::Profiles
            | QueryCapability::GlobalSearch => true,
            QueryCapability::Members | QueryCapability::Mailboxes | QueryCapability::Mail => {
                role == MembershipRole::TenantOwner
            }
        })
    }
}

impl ClientReadModelPort for D1QueryRepository {
    async fn list_clients(
        &self,
        actor: &ActorContext,
        page: &QueryPageRequest,
    ) -> Result<QueryPage<ClientReadProjection>, QueryPortError> {
        let after = client_cursor(page)?;
        let fetch_limit = fetch_limit(page);
        let result = query!(
            &self.database,
            r#"
            SELECT client.client_id, client.kind, client.display_name, client.status, client.version
            FROM clients AS client
            WHERE client.tenant_id = ?
              AND client.client_id > ?
              AND EXISTS (
                  SELECT 1
                  FROM memberships AS membership
                  WHERE membership.tenant_id = client.tenant_id
                    AND membership.actor_id = ?
                    AND membership.status = 'ACTIVE'
                    AND (
                        membership.role = 'TENANT_OWNER'
                        OR (
                            membership.role = 'MEMBER'
                            AND EXISTS (
                                SELECT 1
                                FROM client_grants AS grant_row
                                WHERE grant_row.tenant_id = client.tenant_id
                                  AND grant_row.actor_id = membership.actor_id
                                  AND grant_row.client_id = client.client_id
                            )
                        )
                    )
              )
            ORDER BY client.client_id
            LIMIT ?
            "#,
            actor.tenant_scope().tenant_id().as_str(),
            after.as_str(),
            actor.actor_id().as_str(),
            fetch_limit,
        )
        .map_err(dependency_error)?
        .all()
        .await
        .map_err(dependency_error)?;

        let rows = result.results::<ClientRow>().map_err(dependency_error)?;
        client_page(rows, page)
    }
}

impl ProfileReadModelPort for D1QueryRepository {
    async fn list_profiles(
        &self,
        actor: &ActorContext,
        page: &QueryPageRequest,
        filter: &ProfileDirectoryFilter,
    ) -> Result<QueryPage<ProfileReadProjection>, QueryPortError> {
        let (after_deleted, after_created_at_ms, after_profile_id) =
            profile_directory_cursor(page, filter)?;
        let search = literal_search_pattern(filter.search()).map_err(|_| integrity_error())?;
        let fetch_limit = fetch_limit(page);
        let result = query!(
            &self.database,
            r#"
            SELECT profile.profile_id, profile.display_name, profile.status, profile.version, profile.metadata_version,
                   profile.created_at_ms,
                   assignment.client_id AS linked_client_id, client.display_name AS linked_client_name,
                   profile.active_generation_id,
                   EXISTS (
                       SELECT 1 FROM memberships AS operator_member
                       WHERE operator_member.tenant_id = profile.tenant_id
                         AND operator_member.actor_id = ?
                         AND operator_member.status = 'ACTIVE'
                         AND (
                             operator_member.role = 'TENANT_OWNER'
                             OR (operator_member.role = 'MEMBER' AND EXISTS (
                                 SELECT 1 FROM profile_grants AS operator_grant
                                 WHERE operator_grant.tenant_id = profile.tenant_id
                                   AND operator_grant.profile_id = profile.profile_id
                                   AND operator_grant.actor_id = operator_member.actor_id
                                   AND operator_grant.role = 'PROFILE_OPERATOR'
                             ))
                         )
                   ) AS can_operate
            FROM browser_profiles AS profile
            LEFT JOIN profile_client_assignments AS assignment
              ON assignment.tenant_id = profile.tenant_id
             AND assignment.profile_id = profile.profile_id
             AND assignment.closed_at_ms IS NULL
            LEFT JOIN clients AS client
              ON client.tenant_id = profile.tenant_id
             AND client.client_id = assignment.client_id
             AND EXISTS (
                 SELECT 1 FROM memberships AS client_member
                 WHERE client_member.tenant_id = client.tenant_id
                   AND client_member.actor_id = ?
                   AND client_member.status = 'ACTIVE'
                   AND (client_member.role = 'TENANT_OWNER' OR EXISTS (
                       SELECT 1 FROM client_grants AS client_grant
                       WHERE client_grant.tenant_id = client.tenant_id
                         AND client_grant.client_id = client.client_id
                         AND client_grant.actor_id = client_member.actor_id
                   ))
             )
            WHERE profile.tenant_id = ?
              AND (
                  (profile.status = 'DELETED') > ?
                  OR (
                      (profile.status = 'DELETED') = ?
                      AND (
                          profile.created_at_ms < ?
                          OR (profile.created_at_ms = ? AND profile.profile_id > ?)
                      )
                  )
              )
              AND profile.display_name GLOB ?
              AND (? = '' OR EXISTS (
                  WITH RECURSIVE starts(candidate, pos) AS (
                      SELECT profile.display_name, 1
                      UNION ALL
                      SELECT candidate, pos + 1 FROM starts WHERE pos < length(candidate)
                  )
                  SELECT 1 FROM starts
                  WHERE NOT EXISTS (
                      SELECT 1 FROM json_each(?) AS letter
                      WHERE pos + letter.key > length(candidate)
                         OR instr(letter.value, substr(candidate, pos + letter.key, 1)) = 0
                  )
              ))
              AND (
                  ? = 'ALL'
                  OR (? = 'ACTIVE' AND profile.status <> 'DELETED')
                  OR (? = 'ATTENTION' AND profile.status IN ('DIRTY_LOCAL', 'QUARANTINED', 'SUSPENDED', 'SYNCING', 'DELETING'))
                  OR profile.status = ?
              )
              AND EXISTS (
                  SELECT 1
                  FROM memberships AS membership
                  WHERE membership.tenant_id = profile.tenant_id
                    AND membership.actor_id = ?
                    AND membership.status = 'ACTIVE'
                    AND (
                        membership.role = 'TENANT_OWNER'
                        OR (
                            membership.role = 'MEMBER'
                            AND EXISTS (
                                SELECT 1
                                FROM profile_grants AS grant_row
                                WHERE grant_row.tenant_id = profile.tenant_id
                                  AND grant_row.actor_id = membership.actor_id
                                  AND grant_row.profile_id = profile.profile_id
                            )
                        )
                    )
              )
            ORDER BY (profile.status = 'DELETED'), profile.created_at_ms DESC, profile.profile_id
            LIMIT ?
            "#,
            actor.actor_id().as_str(),
            actor.actor_id().as_str(),
            actor.tenant_scope().tenant_id().as_str(),
            after_deleted,
            after_deleted,
            after_created_at_ms,
            after_created_at_ms,
            after_profile_id.as_str(),
            search.pattern.as_str(),
            search.letters.as_str(),
            search.letters.as_str(),
            filter.status().as_str(),
            filter.status().as_str(),
            filter.status().as_str(),
            filter.status().as_str(),
            actor.actor_id().as_str(),
            fetch_limit,
        )
        .map_err(dependency_error)?
        .all()
        .await
        .map_err(dependency_error)?;

        let rows = result.results::<ProfileRow>().map_err(dependency_error)?;
        profile_page(rows, page, |row| profile_directory_next_cursor(row, filter))
    }
}

impl ClientProfileReadModelPort for D1QueryRepository {
    async fn list_profiles_for_client(
        &self,
        actor: &ActorContext,
        client_id: &ClientId,
        page: &QueryPageRequest,
    ) -> Result<QueryPage<ProfileReadProjection>, QueryPortError> {
        let after = profile_cursor(page)?;
        let fetch_limit = fetch_limit(page);
        let result = query!(
            &self.database,
            r#"
            SELECT profile.profile_id, profile.display_name, profile.status, profile.version, profile.metadata_version,
                   profile.created_at_ms,
                   assignment.client_id AS linked_client_id, client.display_name AS linked_client_name,
                   profile.active_generation_id,
                   EXISTS (
                       SELECT 1 FROM memberships AS operator_member
                       WHERE operator_member.tenant_id = profile.tenant_id
                         AND operator_member.actor_id = ?
                         AND operator_member.status = 'ACTIVE'
                         AND (
                             operator_member.role = 'TENANT_OWNER'
                             OR (operator_member.role = 'MEMBER' AND EXISTS (
                                 SELECT 1 FROM profile_grants AS operator_grant
                                 WHERE operator_grant.tenant_id = profile.tenant_id
                                   AND operator_grant.profile_id = profile.profile_id
                                   AND operator_grant.actor_id = operator_member.actor_id
                                   AND operator_grant.role = 'PROFILE_OPERATOR'
                             ))
                         )
                   ) AS can_operate
            FROM browser_profiles AS profile
            JOIN profile_client_assignments AS assignment
              ON assignment.tenant_id = profile.tenant_id
             AND assignment.profile_id = profile.profile_id
             AND assignment.client_id = ?
             AND assignment.closed_at_ms IS NULL
            LEFT JOIN clients AS client
              ON client.tenant_id = profile.tenant_id
             AND client.client_id = assignment.client_id
             AND EXISTS (
                 SELECT 1 FROM memberships AS client_member
                 WHERE client_member.tenant_id = client.tenant_id
                   AND client_member.actor_id = ?
                   AND client_member.status = 'ACTIVE'
                   AND (client_member.role = 'TENANT_OWNER' OR EXISTS (
                       SELECT 1 FROM client_grants AS client_grant
                       WHERE client_grant.tenant_id = client.tenant_id
                         AND client_grant.client_id = client.client_id
                         AND client_grant.actor_id = client_member.actor_id
                   ))
             )
            WHERE profile.tenant_id = ?
              AND profile.profile_id > ?
              AND EXISTS (
                  SELECT 1
                  FROM memberships AS membership
                  WHERE membership.tenant_id = profile.tenant_id
                    AND membership.actor_id = ?
                    AND membership.status = 'ACTIVE'
                    AND (
                        membership.role = 'TENANT_OWNER'
                        OR (
                            membership.role = 'MEMBER'
                            AND EXISTS (
                                SELECT 1
                                FROM profile_grants AS grant_row
                                WHERE grant_row.tenant_id = profile.tenant_id
                                  AND grant_row.actor_id = membership.actor_id
                                  AND grant_row.profile_id = profile.profile_id
                            )
                        )
                    )
              )
            ORDER BY profile.profile_id
            LIMIT ?
            "#,
            actor.actor_id().as_str(),
            client_id.as_str(),
            actor.actor_id().as_str(),
            actor.tenant_scope().tenant_id().as_str(),
            after.as_str(),
            actor.actor_id().as_str(),
            fetch_limit,
        )
        .map_err(dependency_error)?
        .all()
        .await
        .map_err(dependency_error)?;

        let rows = result.results::<ProfileRow>().map_err(dependency_error)?;
        profile_page(rows, page, |row| {
            cursor(PROFILE_CURSOR_PREFIX, &row.profile_id)
        })
    }
}

impl MemberReadModelPort for D1QueryRepository {
    async fn list_members(
        &self,
        actor: &ActorContext,
        page: &QueryPageRequest,
    ) -> Result<QueryPage<MemberReadProjection>, QueryPortError> {
        let after = member_cursor(page)?;
        let fetch_limit = fetch_limit(page);
        let result = query!(
            &self.database,
            r#"
            SELECT member.actor_id, member.role, member.status, member.version
            FROM memberships AS member
            WHERE member.tenant_id = ?
              AND member.actor_id > ?
              AND EXISTS (
                  SELECT 1
                  FROM memberships AS requester
                  WHERE requester.tenant_id = member.tenant_id
                    AND requester.actor_id = ?
                    AND requester.status = 'ACTIVE'
                    AND requester.role = 'TENANT_OWNER'
              )
            ORDER BY member.actor_id
            LIMIT ?
            "#,
            actor.tenant_scope().tenant_id().as_str(),
            after.as_str(),
            actor.actor_id().as_str(),
            fetch_limit,
        )
        .map_err(dependency_error)?
        .all()
        .await
        .map_err(dependency_error)?;

        let rows = result.results::<MemberRow>().map_err(dependency_error)?;
        member_page(rows, page)
    }
}

impl MailboxReadModelPort for D1QueryRepository {
    async fn list_mailboxes(
        &self,
        actor: &ActorContext,
        page: &QueryPageRequest,
    ) -> Result<QueryPage<MailboxReadProjection>, QueryPortError> {
        let after = mailbox_cursor(page)?;
        let fetch_limit = fetch_limit(page);
        let result = query!(
            &self.database,
            r#"
            SELECT binding.binding_id, binding.provider, binding.status, binding.version
            FROM mailbox_bindings AS binding
            WHERE binding.tenant_id = ?
              AND binding.binding_id > ?
              AND EXISTS (
                  SELECT 1
                  FROM memberships AS requester
                  WHERE requester.tenant_id = binding.tenant_id
                    AND requester.actor_id = ?
                    AND requester.status = 'ACTIVE'
                    AND requester.role = 'TENANT_OWNER'
              )
            ORDER BY binding.binding_id
            LIMIT ?
            "#,
            actor.tenant_scope().tenant_id().as_str(),
            after.as_str(),
            actor.actor_id().as_str(),
            fetch_limit,
        )
        .map_err(dependency_error)?
        .all()
        .await
        .map_err(dependency_error)?;

        let rows = result.results::<MailboxRow>().map_err(dependency_error)?;
        mailbox_page(rows, page)
    }
}

#[derive(Deserialize)]
struct ClientRow {
    client_id: String,
    kind: String,
    display_name: String,
    status: String,
    version: i64,
}

#[derive(Deserialize)]
struct ProfileRow {
    profile_id: String,
    display_name: String,
    status: String,
    version: i64,
    metadata_version: i64,
    created_at_ms: i64,
    linked_client_id: Option<String>,
    linked_client_name: Option<String>,
    active_generation_id: Option<String>,
    can_operate: i64,
}

#[derive(Deserialize)]
struct MemberRow {
    actor_id: String,
    role: String,
    status: String,
    version: i64,
}

#[derive(Deserialize)]
struct MailboxRow {
    binding_id: String,
    provider: String,
    status: String,
    version: i64,
}

fn fetch_limit(page: &QueryPageRequest) -> i64 {
    i64::from(page.limit().value()) + 1
}

fn client_cursor(page: &QueryPageRequest) -> Result<String, QueryPortError> {
    let value = cursor_value(page, CLIENT_CURSOR_PREFIX)?;
    if value.is_empty() {
        return Ok(value);
    }
    ClientId::parse(&value).map_err(|_| invalid_cursor())?;
    Ok(value)
}

fn profile_cursor(page: &QueryPageRequest) -> Result<String, QueryPortError> {
    let value = cursor_value(page, PROFILE_CURSOR_PREFIX)?;
    if value.is_empty() {
        return Ok(value);
    }
    ProfileId::parse(&value).map_err(|_| invalid_cursor())?;
    Ok(value)
}

fn profile_directory_context(filter: &ProfileDirectoryFilter) -> Result<String, QueryPortError> {
    use core::fmt::Write;
    let mut context = format!("{}:", filter.status().as_str());
    for byte in filter.search().as_bytes() {
        write!(&mut context, "{byte:02x}").map_err(|_| integrity_error())?;
    }
    Ok(context)
}

fn profile_directory_cursor(
    page: &QueryPageRequest,
    filter: &ProfileDirectoryFilter,
) -> Result<(i64, i64, String), QueryPortError> {
    let value = cursor_value(page, PROFILE_DIRECTORY_CURSOR_PREFIX)?;
    if value.is_empty() {
        return Ok((0, MAX_D1_JS_INTEGER, String::new()));
    }
    let (context, remainder) = value.split_once(':').ok_or_else(invalid_cursor)?;
    let (search_hex, remainder) = remainder.split_once(':').ok_or_else(invalid_cursor)?;
    if format!("{context}:{search_hex}") != profile_directory_context(filter)? {
        return Err(invalid_cursor());
    }
    let (bucket, remainder) = remainder.split_once(':').ok_or_else(invalid_cursor)?;
    let (created_at_ms, profile_id) = remainder.split_once(':').ok_or_else(invalid_cursor)?;
    let bucket = match bucket {
        "0" => 0,
        "1" => 1,
        _ => return Err(invalid_cursor()),
    };
    let created_at_ms = created_at_ms.parse::<i64>().map_err(|_| invalid_cursor())?;
    if !(0..=MAX_D1_JS_INTEGER).contains(&created_at_ms) {
        return Err(invalid_cursor());
    }
    ProfileId::parse(profile_id).map_err(|_| invalid_cursor())?;
    Ok((bucket, created_at_ms, profile_id.to_owned()))
}

fn profile_directory_next_cursor(
    row: &ProfileRow,
    filter: &ProfileDirectoryFilter,
) -> Result<QueryCursor, QueryPortError> {
    if !(0..=MAX_D1_JS_INTEGER).contains(&row.created_at_ms) {
        return Err(integrity_error());
    }
    let bucket = if profile_status(&row.status)? == ProfileStatus::Deleted {
        1
    } else {
        0
    };
    cursor(
        PROFILE_DIRECTORY_CURSOR_PREFIX,
        &format!(
            "{}:{bucket}:{}:{}",
            profile_directory_context(filter)?,
            row.created_at_ms,
            row.profile_id
        ),
    )
}

fn member_cursor(page: &QueryPageRequest) -> Result<String, QueryPortError> {
    let value = cursor_value(page, MEMBER_CURSOR_PREFIX)?;
    if value.is_empty() {
        return Ok(value);
    }
    ActorId::parse(&value).map_err(|_| invalid_cursor())?;
    Ok(value)
}

fn mailbox_cursor(page: &QueryPageRequest) -> Result<String, QueryPortError> {
    let value = cursor_value(page, MAILBOX_CURSOR_PREFIX)?;
    if value.is_empty() {
        return Ok(value);
    }
    MailboxBindingId::parse(&value).map_err(|_| invalid_cursor())?;
    Ok(value)
}

fn cursor_value(page: &QueryPageRequest, prefix: &str) -> Result<String, QueryPortError> {
    let Some(cursor) = page.cursor() else {
        return Ok(String::new());
    };
    cursor
        .as_str()
        .strip_prefix(prefix)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(invalid_cursor)
}

fn client_page(
    rows: Vec<ClientRow>,
    page: &QueryPageRequest,
) -> Result<QueryPage<ClientReadProjection>, QueryPortError> {
    let limit = usize::from(page.limit().value());
    let has_more = rows.len() > limit;
    let items = rows
        .into_iter()
        .take(limit)
        .map(map_client_row)
        .collect::<Result<Vec<_>, _>>()?;
    let next_cursor = if has_more {
        items
            .last()
            .map(|item| cursor(CLIENT_CURSOR_PREFIX, item.client_id().as_str()))
            .transpose()?
    } else {
        None
    };
    Ok(QueryPage::new(items, next_cursor))
}

fn profile_page(
    rows: Vec<ProfileRow>,
    page: &QueryPageRequest,
    next_cursor_for_row: impl FnOnce(&ProfileRow) -> Result<QueryCursor, QueryPortError>,
) -> Result<QueryPage<ProfileReadProjection>, QueryPortError> {
    let limit = usize::from(page.limit().value());
    let has_more = rows.len() > limit;
    let next_cursor = if has_more {
        rows.get(limit - 1).map(next_cursor_for_row).transpose()?
    } else {
        None
    };
    let items = rows
        .into_iter()
        .take(limit)
        .map(map_profile_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(QueryPage::new(items, next_cursor))
}

fn member_page(
    rows: Vec<MemberRow>,
    page: &QueryPageRequest,
) -> Result<QueryPage<MemberReadProjection>, QueryPortError> {
    let limit = usize::from(page.limit().value());
    let has_more = rows.len() > limit;
    let items = rows
        .into_iter()
        .take(limit)
        .map(map_member_row)
        .collect::<Result<Vec<_>, _>>()?;
    let next_cursor = if has_more {
        items
            .last()
            .map(|item| cursor(MEMBER_CURSOR_PREFIX, item.actor_id().as_str()))
            .transpose()?
    } else {
        None
    };
    Ok(QueryPage::new(items, next_cursor))
}

fn mailbox_page(
    rows: Vec<MailboxRow>,
    page: &QueryPageRequest,
) -> Result<QueryPage<MailboxReadProjection>, QueryPortError> {
    let limit = usize::from(page.limit().value());
    let has_more = rows.len() > limit;
    let items = rows
        .into_iter()
        .take(limit)
        .map(map_mailbox_row)
        .collect::<Result<Vec<_>, _>>()?;
    let next_cursor = if has_more {
        items
            .last()
            .map(|item| cursor(MAILBOX_CURSOR_PREFIX, item.binding_id().as_str()))
            .transpose()?
    } else {
        None
    };
    Ok(QueryPage::new(items, next_cursor))
}

fn cursor(prefix: &str, id: &str) -> Result<QueryCursor, QueryPortError> {
    QueryCursor::parse(format!("{prefix}{id}")).map_err(|_| integrity_error())
}

fn map_client_row(row: ClientRow) -> Result<ClientReadProjection, QueryPortError> {
    Ok(ClientReadProjection::new(
        ClientId::parse(row.client_id).map_err(|_| integrity_error())?,
        client_kind(&row.kind)?,
        row.display_name,
        client_status(&row.status)?,
        aggregate_version(row.version)?,
    ))
}

fn map_profile_row(row: ProfileRow) -> Result<ProfileReadProjection, QueryPortError> {
    let can_operate = match row.can_operate {
        0 => false,
        1 => true,
        _ => return Err(integrity_error()),
    };
    Ok(ProfileReadProjection::new(
        ProfileId::parse(row.profile_id).map_err(|_| integrity_error())?,
        profile_status(&row.status)?,
        aggregate_version(row.version)?,
        aggregate_version(row.metadata_version)?,
        row.linked_client_id
            .map(ClientId::parse)
            .transpose()
            .map_err(|_| integrity_error())?,
        row.active_generation_id
            .map(GenerationId::parse)
            .transpose()
            .map_err(|_| integrity_error())?,
        row.display_name,
    )
    .with_linked_client_name(row.linked_client_name)
    .with_can_operate(can_operate))
}

fn map_member_row(row: MemberRow) -> Result<MemberReadProjection, QueryPortError> {
    Ok(MemberReadProjection::new(
        ActorId::parse(row.actor_id).map_err(|_| integrity_error())?,
        membership_role(&row.role)?,
        membership_status(&row.status)?,
    )
    .with_version(aggregate_version(row.version)?))
}

fn map_mailbox_row(row: MailboxRow) -> Result<MailboxReadProjection, QueryPortError> {
    Ok(MailboxReadProjection::new(
        MailboxBindingId::parse(row.binding_id).map_err(|_| integrity_error())?,
        mailbox_provider(&row.provider)?,
        mailbox_status(&row.status)?,
        aggregate_version(row.version)?,
    ))
}

fn aggregate_version(value: i64) -> Result<AggregateVersion, QueryPortError> {
    let value = u64::try_from(value).map_err(|_| integrity_error())?;
    AggregateVersion::new(value).map_err(|_| integrity_error())
}

fn client_kind(value: &str) -> Result<ClientKind, QueryPortError> {
    match value {
        "PERSON" => Ok(ClientKind::Person),
        "ORGANIZATION" => Ok(ClientKind::Organization),
        _ => Err(integrity_error()),
    }
}

fn client_status(value: &str) -> Result<ClientStatus, QueryPortError> {
    match value {
        "ACTIVE" => Ok(ClientStatus::Active),
        "ARCHIVED" => Ok(ClientStatus::Archived),
        "MERGED" => Ok(ClientStatus::Merged),
        _ => Err(integrity_error()),
    }
}

fn profile_status(value: &str) -> Result<ProfileStatus, QueryPortError> {
    match value {
        "DRAFT" => Ok(ProfileStatus::Draft),
        "QUARANTINED" => Ok(ProfileStatus::Quarantined),
        "READY" => Ok(ProfileStatus::Ready),
        "IN_USE" => Ok(ProfileStatus::InUse),
        "DIRTY_LOCAL" => Ok(ProfileStatus::DirtyLocal),
        "SYNCING" => Ok(ProfileStatus::Syncing),
        "SUSPENDED" => Ok(ProfileStatus::Suspended),
        "DELETING" => Ok(ProfileStatus::Deleting),
        "DELETED" => Ok(ProfileStatus::Deleted),
        _ => Err(integrity_error()),
    }
}

fn membership_role(value: &str) -> Result<MembershipRole, QueryPortError> {
    match value {
        "TENANT_OWNER" => Ok(MembershipRole::TenantOwner),
        "MEMBER" => Ok(MembershipRole::Member),
        _ => Err(integrity_error()),
    }
}

fn membership_status(value: &str) -> Result<MembershipStatus, QueryPortError> {
    match value {
        "ACTIVE" => Ok(MembershipStatus::Active),
        "SUSPENDED" => Ok(MembershipStatus::Suspended),
        "REVOKED" => Ok(MembershipStatus::Revoked),
        _ => Err(integrity_error()),
    }
}

fn mailbox_provider(value: &str) -> Result<MailboxProvider, QueryPortError> {
    MailboxProvider::parse_storage(value).map_err(|_| integrity_error())
}

fn mailbox_status(value: &str) -> Result<MailboxBindingStatus, QueryPortError> {
    match value {
        "ACTIVE" => Ok(MailboxBindingStatus::Active),
        "REVOKED" => Ok(MailboxBindingStatus::Revoked),
        _ => Err(integrity_error()),
    }
}

fn invalid_cursor() -> QueryPortError {
    QueryPortError::new(QueryPortErrorClass::InvalidCursor)
}

fn integrity_error() -> QueryPortError {
    QueryPortError::new(QueryPortErrorClass::IntegrityFailure)
}

fn dependency_error(_error: worker::Error) -> QueryPortError {
    QueryPortError::new(QueryPortErrorClass::DependencyUnavailable)
}

#[cfg(test)]
mod tests {
    use super::{
        ProfileRow, client_cursor, mailbox_cursor, map_profile_row, profile_cursor,
        profile_directory_cursor, profile_directory_next_cursor, profile_page,
    };
    use application_ports::query::{
        QueryCursor, QueryPageRequest, QueryPageSize, QueryPortErrorClass,
    };
    use application_ports::query_profiles::{ProfileDirectoryFilter, ProfileDirectoryStatus};

    #[test]
    fn domain_scoped_cursors_reject_cross_projection_reuse()
    -> Result<(), Box<dyn std::error::Error>> {
        let page = QueryPageRequest::new(
            QueryPageSize::new(25)?,
            Some(QueryCursor::parse("mailboxes:binding_01JQUERY")?),
        );
        assert_eq!(
            client_cursor(&page).err().map(|error| error.class()),
            Some(QueryPortErrorClass::InvalidCursor)
        );
        assert_eq!(mailbox_cursor(&page)?, "binding_01JQUERY");
        Ok(())
    }

    #[test]
    fn profile_query_operate_flag_accepts_only_explicit_boolean_values()
    -> Result<(), Box<dyn std::error::Error>> {
        let row = |can_operate| ProfileRow {
            profile_id: "profile_01JQUERYOPERATE".to_owned(),
            display_name: "Test profile".to_owned(),
            status: "READY".to_owned(),
            version: 3,
            metadata_version: 2,
            created_at_ms: 100,
            linked_client_id: None,
            linked_client_name: None,
            active_generation_id: None,
            can_operate,
        };
        assert!(!map_profile_row(row(0))?.can_operate());
        assert!(map_profile_row(row(1))?.can_operate());
        assert!(map_profile_row(row(2)).is_err());
        Ok(())
    }

    #[test]
    fn profile_directory_cursor_keeps_non_deleted_first_and_rejects_foreign_cursors()
    -> Result<(), Box<dyn std::error::Error>> {
        let page_size = QueryPageSize::new(1)?;
        let filter = ProfileDirectoryFilter::new(None, ProfileDirectoryStatus::Active)
            .map_err(|_| super::integrity_error())?;
        let row = |id: &str, status: &str, time| ProfileRow {
            profile_id: id.to_owned(),
            display_name: id.to_owned(),
            status: status.to_owned(),
            version: 1,
            metadata_version: 1,
            created_at_ms: time,
            linked_client_id: None,
            linked_client_name: None,
            active_generation_id: None,
            can_operate: 0,
        };
        let first_page = QueryPageRequest::new(page_size, None);
        assert_eq!(
            profile_directory_cursor(&first_page, &filter)?,
            (0, super::MAX_D1_JS_INTEGER, String::new())
        );
        const { assert!(super::MAX_D1_JS_INTEGER < i64::MAX) };
        let safe_boundary = QueryCursor::parse(format!(
            "profile-directory-v2:ACTIVE::0:{}:profile_01JQUERYNEW",
            super::MAX_D1_JS_INTEGER
        ))?;
        assert_eq!(
            profile_directory_cursor(
                &QueryPageRequest::new(page_size, Some(safe_boundary)),
                &filter
            )?,
            (
                0,
                super::MAX_D1_JS_INTEGER,
                "profile_01JQUERYNEW".to_owned()
            )
        );
        let page = profile_page(
            vec![
                row("profile_01JQUERYNEW", "READY", 200),
                row("profile_01JQUERYOLD", "DRAFT", 100),
                row("profile_01JQUERYDELETED", "DELETED", 300),
            ],
            &first_page,
            |row| profile_directory_next_cursor(row, &filter),
        )?;
        let next = page
            .next_cursor()
            .ok_or_else(super::integrity_error)?
            .clone();
        assert_eq!(
            next.as_str(),
            "profile-directory-v2:ACTIVE::0:200:profile_01JQUERYNEW"
        );
        assert_eq!(
            profile_directory_cursor(
                &QueryPageRequest::new(page_size, Some(next.clone())),
                &filter
            )?,
            (0, 200, "profile_01JQUERYNEW".to_owned())
        );
        assert_eq!(
            profile_directory_next_cursor(
                &row("profile_01JQUERYDELETED", "DELETED", 300),
                &filter
            )?
            .as_str(),
            "profile-directory-v2:ACTIVE::1:300:profile_01JQUERYDELETED"
        );
        let changed_filter =
            ProfileDirectoryFilter::new(Some("other"), ProfileDirectoryStatus::Active)
                .map_err(|_| super::integrity_error())?;
        assert_eq!(
            profile_directory_cursor(
                &QueryPageRequest::new(page_size, Some(next)),
                &changed_filter
            )
            .err()
            .map(|error| error.class()),
            Some(QueryPortErrorClass::InvalidCursor)
        );
        for value in [
            "profiles:profile_01JQUERYNEW",
            "profile-directory:0:100:profile_01JQUERYNEW",
            "profile-directory-v2:ACTIVE::2:100:profile_01JQUERYNEW",
            "profile-directory-v2:ACTIVE::0:-1:profile_01JQUERYNEW",
            "profile-directory-v2:ACTIVE::0:abc:profile_01JQUERYNEW",
            "profile-directory-v2:ACTIVE::0:100:invalid id",
        ] {
            let page = QueryPageRequest::new(page_size, Some(QueryCursor::parse(value)?));
            assert_eq!(
                profile_directory_cursor(&page, &filter)
                    .err()
                    .map(|error| error.class()),
                Some(QueryPortErrorClass::InvalidCursor)
            );
        }
        let beyond_js_number = QueryCursor::parse(format!(
            "profile-directory-v2:ACTIVE::0:{}:profile_01JQUERYNEW",
            super::MAX_D1_JS_INTEGER + 1
        ))?;
        let page = QueryPageRequest::new(page_size, Some(beyond_js_number));
        assert_eq!(
            profile_directory_cursor(&page, &filter)
                .err()
                .map(|error| error.class()),
            Some(QueryPortErrorClass::InvalidCursor)
        );
        assert_eq!(
            profile_directory_next_cursor(
                &row("profile_01JQUERYNEW", "READY", super::MAX_D1_JS_INTEGER + 1),
                &filter
            )
            .err()
            .map(|error| error.class()),
            Some(QueryPortErrorClass::IntegrityFailure)
        );
        let client_page = QueryPageRequest::new(
            page_size,
            Some(QueryCursor::parse("profiles:profile_01JQUERYNEW")?),
        );
        assert_eq!(profile_cursor(&client_page)?, "profile_01JQUERYNEW");
        Ok(())
    }
}
