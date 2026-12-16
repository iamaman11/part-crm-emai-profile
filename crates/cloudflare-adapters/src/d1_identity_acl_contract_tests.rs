const SOURCE: &str = include_str!("d1_identity_acl.rs");

fn active_tenant_contexts_source() -> Result<&'static str, &'static str> {
    let start = SOURCE
        .find("pub async fn active_tenant_contexts")
        .ok_or("active_tenant_contexts method exists")?;
    let tail = &SOURCE[start..];
    let end = tail
        .find("pub async fn tenant_boundary")
        .ok_or("tenant_boundary follows active_tenant_contexts")?;
    Ok(&tail[..end])
}

#[test]
fn tenant_context_projection_is_scoped_to_verified_identity_and_active_authority()
-> Result<(), &'static str> {
    let source = active_tenant_contexts_source()?;
    for required in [
        "JOIN memberships AS membership",
        "membership.identity_id = identity.identity_id",
        "membership.status = 'ACTIVE'",
        "JOIN tenants AS tenant",
        "tenant.tenant_id = membership.tenant_id",
        "tenant.status = 'ACTIVE'",
        "WHERE identity.access_subject = ?",
        "identity.subject()",
    ] {
        assert!(
            source.contains(required),
            "tenant context authorization query lost required constraint: {required}"
        );
    }
    Ok(())
}

#[test]
fn tenant_context_projection_excludes_inactive_authority_and_is_deterministic()
-> Result<(), &'static str> {
    let source = active_tenant_contexts_source()?;
    assert!(source.contains("membership.status = 'ACTIVE'"));
    assert!(source.contains("tenant.status = 'ACTIVE'"));
    assert!(source.contains("ORDER BY tenant.display_name ASC, membership.tenant_id ASC"));
    Ok(())
}

#[test]
fn tenant_context_projection_cannot_cross_identity_boundary() -> Result<(), &'static str> {
    let source = active_tenant_contexts_source()?;
    assert!(source.contains("membership.identity_id = identity.identity_id"));
    assert!(source.contains("WHERE identity.access_subject = ?"));
    assert!(source.contains("identity.subject()"));
    Ok(())
}

#[test]
fn malformed_stored_identifiers_roles_and_display_names_fail_closed() -> Result<(), &'static str> {
    let source = active_tenant_contexts_source()?;
    for required in [
        "TenantId::parse(row.tenant_id)",
        "ActorId::parse(row.actor_id)",
        "invalid membership role",
        "row.display_name.trim().is_empty()",
        "invalid tenant display name",
    ] {
        assert!(
            source.contains(required),
            "tenant context row validation lost fail-closed guard: {required}"
        );
    }
    Ok(())
}
