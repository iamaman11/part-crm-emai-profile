use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const PROFILE_STATUSES: [&str; 9] = [
    "DRAFT",
    "QUARANTINED",
    "READY",
    "IN_USE",
    "DIRTY_LOCAL",
    "SYNCING",
    "SUSPENDED",
    "DELETING",
    "DELETED",
];
pub const PROFILE_DIRECTORY_FILTERS: [&str; 6] =
    ["ACTIVE", "READY", "IN_USE", "ATTENTION", "DELETED", "ALL"];
pub const MEMBERSHIP_ROLES: [&str; 2] = ["TENANT_OWNER", "MEMBER"];
pub const MEMBERSHIP_STATUSES: [&str; 3] = ["ACTIVE", "SUSPENDED", "REVOKED"];
pub const MAILBOX_PROVIDERS: [&str; 4] =
    ["GMAIL_API", "IMAP", "BROWSER_FALLBACK", "MICROSOFT_GRAPH"];
pub const MAILBOX_STATUSES: [&str; 4] = ["ACTIVE", "AUTH_REQUIRED", "SUSPENDED", "REVOKED"];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileListItemDto {
    pub profile_id: String,
    pub display_name: String,
    pub status: String,
    pub version: u64,
    pub metadata_version: u64,
    pub linked_client_id: Option<String>,
    pub linked_client_name: Option<String>,
    pub active_generation_id: Option<String>,
    pub can_operate: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileListPageDto {
    pub profiles: Vec<ProfileListItemDto>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberListItemDto {
    pub actor_id: String,
    pub role: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberListPageDto {
    pub members: Vec<MemberListItemDto>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailboxListItemDto {
    pub binding_id: String,
    pub provider: String,
    pub status: String,
    pub version: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailboxListPageDto {
    pub mailboxes: Vec<MailboxListItemDto>,
    pub next_cursor: Option<String>,
}

#[must_use]
pub fn openapi_fragment() -> Value {
    json!({
        "paths": {
            "/api/v1/tenants/{tenantId}/profiles": {
                "get": list_operation("listProfiles", "ProfileListPageDto", None, true)
            },
            "/api/v1/tenants/{tenantId}/clients/{clientId}/profiles": {
                "get": list_operation("listClientProfiles", "ProfileListPageDto", Some("clientId"), false)
            },
            "/api/v1/tenants/{tenantId}/members": {
                "get": list_operation("listMembers", "MemberListPageDto", None, false)
            },
            "/api/v1/tenants/{tenantId}/mailboxes": {
                "get": list_operation("listMailboxes", "MailboxListPageDto", None, false)
            }
        },
        "components": {
            "schemas": {
                "OperatorProfileStatus": string_enum(&PROFILE_STATUSES),
                "OperatorProfileDirectoryFilter": string_enum(&PROFILE_DIRECTORY_FILTERS),
                "OperatorMembershipRole": string_enum(&MEMBERSHIP_ROLES),
                "OperatorMembershipStatus": string_enum(&MEMBERSHIP_STATUSES),
                "OperatorMailboxProvider": string_enum(&MAILBOX_PROVIDERS),
                "OperatorMailboxStatus": string_enum(&MAILBOX_STATUSES),
                "ProfileListItemDto": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["profileId", "displayName", "status", "version", "metadataVersion", "linkedClientId", "activeGenerationId", "canOperate"],
                    "properties": {
                        "profileId": {"type": "string", "minLength": 8, "maxLength": 96},
                        "displayName": {"type": "string", "minLength": 1, "maxLength": 80},
                        "status": schema_ref("OperatorProfileStatus"),
                        "version": {"type": "integer", "minimum": 1},
                        "metadataVersion": {"type": "integer", "minimum": 1},
                        "linkedClientId": nullable_opaque_id_schema(),
                        "linkedClientName": {
                            "oneOf": [{"type": "string", "minLength": 1, "maxLength": 200}, {"type": "null"}]
                        },
                        "activeGenerationId": nullable_opaque_id_schema(),
                        "canOperate": {"type": "boolean"}
                    }
                },
                "ProfileListPageDto": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["profiles", "nextCursor"],
                    "properties": {
                        "profiles": {
                            "type": "array",
                            "maxItems": 100,
                            "items": schema_ref("ProfileListItemDto")
                        },
                        "nextCursor": nullable_cursor_schema()
                    }
                },
                "MemberListItemDto": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["actorId", "role", "status"],
                    "properties": {
                        "actorId": {"type": "string", "minLength": 8, "maxLength": 96},
                        "role": schema_ref("OperatorMembershipRole"),
                        "status": schema_ref("OperatorMembershipStatus"),
                        "version": {"type": "integer", "minimum": 1}
                    }
                },
                "MemberListPageDto": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["members", "nextCursor"],
                    "properties": {
                        "members": {
                            "type": "array",
                            "maxItems": 100,
                            "items": schema_ref("MemberListItemDto")
                        },
                        "nextCursor": nullable_cursor_schema()
                    }
                },
                "MailboxListItemDto": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["bindingId", "provider", "status", "version"],
                    "properties": {
                        "bindingId": {"type": "string", "minLength": 8, "maxLength": 96},
                        "provider": schema_ref("OperatorMailboxProvider"),
                        "status": schema_ref("OperatorMailboxStatus"),
                        "version": {"type": "integer", "minimum": 1}
                    }
                },
                "MailboxListPageDto": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["mailboxes", "nextCursor"],
                    "properties": {
                        "mailboxes": {
                            "type": "array",
                            "maxItems": 100,
                            "items": schema_ref("MailboxListItemDto")
                        },
                        "nextCursor": nullable_cursor_schema()
                    }
                }
            }
        }
    })
}

fn list_operation(
    operation_id: &str,
    response_schema: &str,
    resource_id: Option<&str>,
    profile_directory: bool,
) -> Value {
    let mut parameters = vec![
        json!({"$ref": "#/components/parameters/CorrelationHeader"}),
        json!({
            "name": "tenantId",
            "in": "path",
            "required": true,
            "schema": {"type": "string"}
        }),
    ];
    if let Some(resource_id) = resource_id {
        parameters.push(json!({
            "name": resource_id,
            "in": "path",
            "required": true,
            "schema": {"type": "string", "minLength": 8, "maxLength": 96}
        }));
    }
    parameters.extend([
        json!({
            "name": "limit",
            "in": "query",
            "required": false,
            "schema": {"type": "integer", "minimum": 1, "maximum": 100, "default": 50}
        }),
        json!({
            "name": "cursor",
            "in": "query",
            "required": false,
            "schema": {"type": "string", "minLength": 1, "maxLength": 512}
        }),
    ]);
    if profile_directory {
        parameters.push(json!({
            "name": "search", "in": "query", "required": false,
            "schema": {"type": "string", "maxLength": 80}
        }));
        parameters.push(json!({
            "name": "status", "in": "query", "required": false,
            "schema": schema_ref("OperatorProfileDirectoryFilter")
        }));
    }
    if operation_id == "listMembers" {
        parameters.push(json!({
            "name": "includeVersion", "in": "query", "required": false,
            "schema": {"type": "boolean"}
        }));
    }
    json!({
        "operationId": operation_id,
        "parameters": parameters,
        "responses": {
            "200": {
                "description": "Authorized bounded query page",
                "content": {
                    "application/json": {
                        "schema": schema_ref(response_schema)
                    }
                }
            },
            "400": problem_response(),
            "404": problem_response(),
            "500": problem_response(),
            "503": problem_response()
        }
    })
}

fn schema_ref(name: &str) -> Value {
    json!({"$ref": format!("#/components/schemas/{name}")})
}

fn string_enum(values: &[&str]) -> Value {
    json!({"type": "string", "enum": values})
}

fn nullable_opaque_id_schema() -> Value {
    json!({
        "oneOf": [
            {"type": "string", "minLength": 8, "maxLength": 96},
            {"type": "null"}
        ]
    })
}

fn nullable_cursor_schema() -> Value {
    json!({
        "oneOf": [
            {"type": "string", "maxLength": 512},
            {"type": "null"}
        ]
    })
}

fn problem_response() -> Value {
    json!({
        "description": "Problem response",
        "content": {
            "application/problem+json": {
                "schema": schema_ref("Problem")
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{
        MailboxListPageDto, MemberListPageDto, ProfileListItemDto, ProfileListPageDto,
        openapi_fragment,
    };

    #[test]
    fn operator_query_contract_has_bounded_list_paths() {
        let document = openapi_fragment();
        for path in [
            "/api/v1/tenants/{tenantId}/profiles",
            "/api/v1/tenants/{tenantId}/clients/{clientId}/profiles",
            "/api/v1/tenants/{tenantId}/members",
            "/api/v1/tenants/{tenantId}/mailboxes",
        ] {
            assert!(document["paths"][path]["get"].is_object());
        }
        assert_eq!(
            document["paths"]["/api/v1/tenants/{tenantId}/clients/{clientId}/profiles"]["get"]["operationId"],
            "listClientProfiles"
        );
    }

    #[test]
    fn operator_query_enum_names_are_fragment_scoped() {
        let document = openapi_fragment();
        let schemas = &document["components"]["schemas"];
        for name in [
            "OperatorProfileStatus",
            "OperatorMembershipRole",
            "OperatorMembershipStatus",
            "OperatorMailboxProvider",
            "OperatorMailboxStatus",
        ] {
            assert!(schemas.get(name).is_some());
        }
        assert_eq!(
            schemas["OperatorMailboxProvider"]["enum"],
            serde_json::json!(["GMAIL_API", "IMAP", "BROWSER_FALLBACK", "MICROSOFT_GRAPH"])
        );
        for globally_reserved in [
            "ProfileStatus",
            "MembershipRole",
            "MembershipStatus",
            "MailboxProvider",
            "MailboxStatus",
        ] {
            assert!(schemas.get(globally_reserved).is_none());
        }
    }

    #[test]
    fn list_pages_keep_nullable_cursor_on_wire() -> Result<(), Box<dyn std::error::Error>> {
        let profiles = serde_json::to_value(ProfileListPageDto {
            profiles: Vec::new(),
            next_cursor: None,
        })?;
        let members = serde_json::to_value(MemberListPageDto {
            members: Vec::new(),
            next_cursor: None,
        })?;
        let mailboxes = serde_json::to_value(MailboxListPageDto {
            mailboxes: Vec::new(),
            next_cursor: None,
        })?;
        assert!(profiles.get("nextCursor").is_some());
        assert!(members.get("nextCursor").is_some());
        assert!(mailboxes.get("nextCursor").is_some());
        Ok(())
    }

    #[test]
    fn profile_list_exposes_explicit_operator_permission_not_merely_visibility()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = openapi_fragment();
        let item = &schema["components"]["schemas"]["ProfileListItemDto"];
        assert!(
            item["required"]
                .as_array()
                .is_some_and(|required| { required.iter().any(|field| field == "canOperate") })
        );
        assert_eq!(item["properties"]["canOperate"]["type"], "boolean");
        let viewer = ProfileListItemDto {
            profile_id: "profile_visible_only".to_owned(),
            display_name: "Visible only".to_owned(),
            status: "READY".to_owned(),
            version: 3,
            metadata_version: 2,
            linked_client_id: None,
            linked_client_name: None,
            active_generation_id: None,
            can_operate: false,
        };
        let wire = serde_json::to_value(&viewer)?;
        assert_eq!(wire["canOperate"], false);
        let decoded: ProfileListItemDto = serde_json::from_value(wire)?;
        assert!(!decoded.can_operate);
        Ok(())
    }
}
