use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Discovery only. A hint never authorizes a local or R2 deletion.
pub const BRIDGE_PROFILE_CLEANUP_PATH: &str = "/bridge/v1/tenants/{tenantId}/profile-cleanup";
pub const CLEANUP_PAGE_SIZE: usize = 64;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeCleanupRequest {
    pub after_profile_id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeCleanupCandidate {
    pub profile_id: String,
    pub generation_id: String,
    pub local_version: u64,
    /// Absent for READY profiles needing an independent CURRENT proof.
    pub deleted_version: Option<u64>,
}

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
pub const PROFILE_GRANT_ROLES: [&str; 2] = ["PROFILE_VIEWER", "PROFILE_OPERATOR"];
pub const GENERATION_STATUSES: [&str; 3] = ["REGISTERED", "VERIFIED", "QUARANTINED"];
/// A P-256 machine-authenticated, read-only terminal D1 receipt for the
/// existing ProfileBridge local file owner; never a browser-supplied delete grant.
pub const BRIDGE_PROFILE_DELETE_READBACK_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/delete-readback";
/// Read-only machine-authorized confirmation of the exact active VERIFIED
/// generation before an intentional clean local READY copy eviction.
pub const BRIDGE_PROFILE_LOCAL_COPY_READBACK_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/local-copy-readback";
/// Fresh machine-authorized profile state before native browser Open.
pub const BRIDGE_PROFILE_OPEN_READBACK_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/open-readback";
/// Machine-bound DRAFT launch intent in the existing Coordinator.
pub const BRIDGE_PROFILE_DRAFT_OPEN_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/draft-open";
pub const BRIDGE_PROFILE_GENERATION_UPLOAD_CAPABILITY_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-successor/upload-capability";
pub const BRIDGE_PROFILE_GENERATION_COMMIT_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-successor/commit";
pub const BRIDGE_PROFILE_GENERATION_OBSERVE_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-successor/observe";
pub const BRIDGE_PROFILE_GENERATION_RETRY_DECISION_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-successor/retry-decision";
pub const BRIDGE_PROFILE_GENERATION_LOCAL_UNSYNCED_RETRY_DECISION_PATH_TEMPLATE: &str = "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-successor/local-unsynced/retry-decision";
pub const BRIDGE_PROFILE_CURRENT_COLD_RETIREMENT_PATH_TEMPLATE: &str = "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-successor/cold-current-retirement";
/// Explicit owner/device-signed staging-only maintenance of one historical,
/// nonCURRENT VERIFIED generation; not a user Open/Restore/Sync path.
pub const BRIDGE_PROFILE_STAGING_LEGACY_RETIREMENT_PATH_TEMPLATE: &str = "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-successor/staging-legacy-retirement";

/// The same signed device independently cold-restored the exact current R2
/// BPGC into a disposable local folder, compared every native Firefox byte
/// with its clean original under the OS lock, and attests that completed
/// recovery. The Worker separately re-authenticates the BPGC metadata and
/// original sealed snapshot digest; a caller-supplied SHA is never authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeCurrentColdRetirementRequest {
    pub current_generation_id: String,
    pub expected_profile_version: u64,
    pub metadata_prelude_hex: String,
    pub restored_native_sha256: String,
}

/// Only D1 can admit the exact delayed retirement. A false response does
/// not authorize an R2 effect or change an already committed browser Save.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeCurrentColdRetirementResponse {
    pub admitted: bool,
}

/// One exact immutable old and CURRENT descriptor pair, never a prefix or
/// inferred range. D1 and R2 independently verify every supplied identifier,
/// current version, device grant and digest before a delayed deletion intent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeStagingLegacyRetirementRequest {
    pub old_generation_id: String,
    pub old_object_key: String,
    pub old_metadata_digest: String,
    pub old_container_digest: String,
    pub current_generation_id: String,
    pub current_object_key: String,
    pub current_metadata_digest: String,
    pub current_container_digest: String,
    pub expected_profile_version: u64,
}

/// Machine-authenticated, read-only exact successor reconciliation. No
/// credential, lease/fencing token, signed URL or optimistic write version is
/// supplied by the client. Server compares the existing D1 commit journal
/// against the live Profile pointer and current actor/device authorization.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationSuccessorObserveRequest {
    pub base_generation_id: String,
    pub generation_id: String,
    pub object_key: String,
    pub metadata_digest: String,
    pub container_digest: String,
    pub container_bytes: u64,
}

/// `activeExact` proves only a D1 commit already completed. When true,
/// `expectedProfileVersion` is the predecessor version stored in that exact
/// D1 command. Neither field proves browser usability or grants write authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationSuccessorObserveResponse {
    pub active_exact: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_profile_version: Option<u64>,
}

/// A fresh writer may ask for one exact unapplied-attempt verdict. This is
/// read-only eligibility, never an upload grant or replayable old fence.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationSuccessorRetryDecisionRequest {
    pub attempt: BridgeGenerationSuccessorObserveRequest,
    pub coordinator_session_id: String,
    pub coordinator_fencing_token: String,
    pub coordinator_epoch: u64,
}

/// Lone LOCAL_UNSYNCED has no candidate: only request D1 base nonapplication
/// under a NEW live writer witness. Never carries a stale fence or upload URL.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationLocalUnsyncedRetryDecisionRequest {
    pub base_generation_id: String,
    pub coordinator_session_id: String,
    pub coordinator_fencing_token: String,
    pub coordinator_epoch: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BridgeGenerationSuccessorRetryVerdict {
    NotAppliedRetryable,
    Blocked,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationSuccessorRetryDecisionResponse {
    pub verdict: BridgeGenerationSuccessorRetryVerdict,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProfileStatusDto {
    Draft,
    Quarantined,
    Ready,
    InUse,
    DirtyLocal,
    Syncing,
    Suspended,
    Deleting,
    Deleted,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GenerationStatusDto {
    Registered,
    Verified,
    Quarantined,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileProjectionDto {
    pub profile_id: String,
    pub display_name: String,
    pub status: ProfileStatusDto,
    pub version: u64,
    pub metadata_version: u64,
    /// D1 CURRENT pointer only. A pointer change is not by itself a new Save receipt.
    pub active_generation_id: Option<String>,
    pub linked_client_id: Option<String>,
    /// Explicit profile Operate permission; View alone never authorizes Open.
    pub can_operate: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeReadyLocalCopyReadback {
    pub profile_id: String,
    pub profile_version: u64,
    pub generation_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeProfileOpenReadback {
    pub profile_id: String,
    pub profile_version: u64,
    pub status: ProfileStatusDto,
    pub generation_id: Option<String>,
    pub device_authorized: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeDraftOpenRequest {
    pub profile_version: u64,
    pub attempt_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeDraftOpenResponse {
    pub profile_id: String,
    pub profile_version: u64,
    pub launch_intent_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileCreateRequest {
    pub profile_id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileRenameRequest {
    pub display_name: String,
    pub expected_metadata_version: u64,
}

/// Strict, versioned user action; the D1 command is replay-safe for this exact
/// tenant/profile/version, and each R2 effect is limited to frozen keys.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileDeleteRequest {
    pub expected_profile_version: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileDeleteResponse {
    pub profile_id: String,
    pub status: ProfileStatusDto,
    pub pending_objects: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileGrantRequest {
    pub role: String,
    pub reason: String,
    pub expected_metadata_version: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GenerationProjectionDto {
    pub generation_id: String,
    pub metadata_digest: String,
    pub container_digest: String,
    pub status: GenerationStatusDto,
    pub version: u64,
    pub verification_reference: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegisterGenerationRequest {
    pub generation_id: String,
    pub object_key: String,
    pub metadata_digest: String,
    pub container_digest: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyGenerationRequest {
    pub expected_generation_version: u64,
    pub verification_reference: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileGenerationVersionRequest {
    pub expected_profile_version: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuarantineGenerationRequest {
    pub expected_generation_version: u64,
}

/// Canonical machine request for both immutable successor upload preparation and final commit.
/// Machine identity, actor, tenant/profile path identity, optimistic profile version and coordinator
/// version/sequence are intentionally server-owned and therefore absent from this DTO.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeProfileGenerationSuccessorRequest {
    base_generation_id: String,
    generation_id: String,
    object_key: String,
    metadata_digest: String,
    container_digest: String,
    container_bytes: u64,
    coordinator_session_id: String,
    coordinator_fencing_token: String,
    coordinator_epoch: u64,
}

impl BridgeProfileGenerationSuccessorRequest {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        base_generation_id: &str,
        generation_id: &str,
        object_key: &str,
        metadata_digest: &str,
        container_digest: &str,
        container_bytes: u64,
        coordinator_session_id: &str,
        coordinator_fencing_token: &str,
        coordinator_epoch: u64,
    ) -> Self {
        Self {
            base_generation_id: base_generation_id.to_owned(),
            generation_id: generation_id.to_owned(),
            object_key: object_key.to_owned(),
            metadata_digest: metadata_digest.to_owned(),
            container_digest: container_digest.to_owned(),
            container_bytes,
            coordinator_session_id: coordinator_session_id.to_owned(),
            coordinator_fencing_token: coordinator_fencing_token.to_owned(),
            coordinator_epoch,
        }
    }

    #[must_use]
    pub fn base_generation_id(&self) -> &str {
        &self.base_generation_id
    }

    #[must_use]
    pub fn generation_id(&self) -> &str {
        &self.generation_id
    }

    #[must_use]
    pub fn object_key(&self) -> &str {
        &self.object_key
    }

    #[must_use]
    pub fn metadata_digest(&self) -> &str {
        &self.metadata_digest
    }

    #[must_use]
    pub fn container_digest(&self) -> &str {
        &self.container_digest
    }

    #[must_use]
    pub const fn container_bytes(&self) -> u64 {
        self.container_bytes
    }

    #[must_use]
    pub fn coordinator_session_id(&self) -> &str {
        &self.coordinator_session_id
    }

    #[must_use]
    pub fn coordinator_fencing_token(&self) -> &str {
        &self.coordinator_fencing_token
    }

    #[must_use]
    pub const fn coordinator_epoch(&self) -> u64 {
        self.coordinator_epoch
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BridgeGenerationUploadHeader {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationUploadCapabilityResponse {
    pub state: String,
    pub method: Option<String>,
    pub url: Option<String>,
    pub headers: Vec<BridgeGenerationUploadHeader>,
    pub expires_seconds: Option<u32>,
}

impl BridgeGenerationUploadCapabilityResponse {
    #[must_use]
    pub fn verified() -> Self {
        Self {
            state: "verified".to_owned(),
            method: None,
            url: None,
            headers: Vec::new(),
            expires_seconds: None,
        }
    }

    #[must_use]
    pub fn upload_required(url: &str, headers: &[(String, String)], expires_seconds: u32) -> Self {
        Self {
            state: "uploadRequired".to_owned(),
            method: Some("PUT".to_owned()),
            url: Some(url.to_owned()),
            headers: headers
                .iter()
                .map(|(name, value)| BridgeGenerationUploadHeader {
                    name: name.clone(),
                    value: value.clone(),
                })
                .collect(),
            expires_seconds: Some(expires_seconds),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BridgeGenerationSuccessorCommitOutcomeDto {
    Activated,
    AlreadyActive,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationSuccessorCommitResponse {
    pub outcome: BridgeGenerationSuccessorCommitOutcomeDto,
}

#[must_use]
pub fn openapi_fragment() -> Value {
    json!({
        "paths": {},
        "components": {
            "schemas": {
                "ProfileStatusDto": string_enum(&PROFILE_STATUSES),
                "ProfileGrantRoleDto": string_enum(&PROFILE_GRANT_ROLES),
                "GenerationStatusDto": string_enum(&GENERATION_STATUSES),
                "ProfileProjectionDto": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["profileId", "displayName", "status", "version", "metadataVersion", "activeGenerationId", "linkedClientId", "canOperate"],
                    "properties": {
                        "profileId": opaque_id_schema(),
                        "displayName": {"type": "string", "minLength": 1, "maxLength": 80},
                        "status": schema_ref("ProfileStatusDto"),
                        "version": positive_version_schema(),
                        "metadataVersion": positive_version_schema(),
                        "activeGenerationId": nullable_opaque_id_schema(),
                        "linkedClientId": nullable_opaque_id_schema(),
                        "canOperate": {"type": "boolean"}
                    }
                },
                "ProfileCreateRequestDto": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["profileId", "displayName"],
                    "properties": {
                        "profileId": opaque_id_schema(),
                        "displayName": {"type": "string", "minLength": 1, "maxLength": 80},
                        "clientId": opaque_id_schema()
                    }
                },
                "ProfileRenameRequestDto": {
                    "type": "object", "additionalProperties": false,
                    "required": ["displayName", "expectedMetadataVersion"],
                    "properties": {
                        "displayName": {"type": "string", "minLength": 1, "maxLength": 80},
                        "expectedMetadataVersion": positive_version_schema()
                    }
                },
                "ProfileGrantRequestDto": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["role", "reason", "expectedMetadataVersion"],
                    "properties": {
                        "role": schema_ref("ProfileGrantRoleDto"),
                        "reason": {"type": "string"},
                        "expectedMetadataVersion": positive_version_schema()
                    }
                },
                "GenerationProjectionDto": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["generationId", "metadataDigest", "containerDigest", "status", "version", "verificationReference"],
                    "properties": {
                        "generationId": opaque_id_schema(),
                        "metadataDigest": sha256_schema(),
                        "containerDigest": sha256_schema(),
                        "status": schema_ref("GenerationStatusDto"),
                        "version": positive_version_schema(),
                        "verificationReference": nullable_verification_reference_schema()
                    }
                },
                "RegisterGenerationRequest": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["generationId", "objectKey", "metadataDigest", "containerDigest"],
                    "properties": {
                        "generationId": opaque_id_schema(),
                        "objectKey": {"type": "string", "minLength": 16, "maxLength": 512, "pattern": "^(?!/)(?!.*\\.\\.)[A-Za-z0-9_.:/-]+$"},
                        "metadataDigest": sha256_schema(),
                        "containerDigest": sha256_schema()
                    }
                },
                "VerifyGenerationRequest": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["expectedGenerationVersion", "verificationReference"],
                    "properties": {
                        "expectedGenerationVersion": positive_version_schema(),
                        "verificationReference": {"type": "string", "minLength": 8, "maxLength": 256, "pattern": "^[A-Za-z0-9_:-]+$"}
                    }
                },
                "ProfileGenerationVersionRequest": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["expectedProfileVersion"],
                    "properties": {"expectedProfileVersion": positive_version_schema()}
                },
                "QuarantineGenerationRequest": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["expectedGenerationVersion"],
                    "properties": {"expectedGenerationVersion": positive_version_schema()}
                }
            }
        }
    })
}

fn schema_ref(name: &str) -> Value {
    json!({"$ref": format!("#/components/schemas/{name}")})
}

fn string_enum(values: &[&str]) -> Value {
    json!({"type": "string", "enum": values})
}

fn opaque_id_schema() -> Value {
    json!({"type": "string", "minLength": 8, "maxLength": 96})
}

fn nullable_opaque_id_schema() -> Value {
    json!({"oneOf": [{"type": "string", "minLength": 8, "maxLength": 96}, {"type": "null"}]})
}

fn nullable_verification_reference_schema() -> Value {
    json!({"oneOf": [{"type": "string", "minLength": 8, "maxLength": 256, "pattern": "^[A-Za-z0-9_:-]+$"}, {"type": "null"}]})
}

fn positive_version_schema() -> Value {
    json!({"type": "integer", "minimum": 1})
}

fn sha256_schema() -> Value {
    json!({"type": "string", "pattern": "^[0-9a-f]{64}$"})
}

#[cfg(test)]
mod tests {
    use super::{
        BridgeCurrentColdRetirementResponse, BridgeGenerationLocalUnsyncedRetryDecisionRequest,
        BridgeGenerationSuccessorObserveRequest, BridgeGenerationSuccessorObserveResponse,
        BridgeGenerationSuccessorRetryDecisionRequest,
        BridgeGenerationSuccessorRetryDecisionResponse, BridgeGenerationUploadCapabilityResponse,
        BridgeProfileGenerationSuccessorRequest, ProfileCreateRequest, ProfileGrantRequest,
        ProfileProjectionDto, ProfileStatusDto, RegisterGenerationRequest, openapi_fragment,
    };
    use serde_json::{Value, json};

    #[test]
    fn cold_retirement_response_is_typed_and_never_returns_delete_capabilities()
    -> Result<(), Box<dyn std::error::Error>> {
        let response = BridgeCurrentColdRetirementResponse { admitted: true };
        assert_eq!(serde_json::to_value(response)?, json!({"admitted": true}));
        assert!(
            !serde_json::from_value::<BridgeCurrentColdRetirementResponse>(
                json!({"admitted": false}),
            )?
            .admitted
        );
        for invalid in [
            json!({"admitted": "true"}),
            json!({"admitted": true, "objectKey": "untrusted"}),
            json!({"admitted": true, "deleteToken": "untrusted"}),
            json!({}),
        ] {
            assert!(
                serde_json::from_value::<BridgeCurrentColdRetirementResponse>(invalid).is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn profile_mutations_are_strict_and_reject_legacy_request_digest() {
        let legacy = r#"{"profileId":"profile_01JTEST","displayName":"Test profile"}"#;
        let roundtrip = serde_json::from_str::<ProfileCreateRequest>(legacy)
            .ok()
            .and_then(|create| serde_json::to_string(&create).ok());
        assert_eq!(roundtrip.as_deref(), Some(legacy));
        assert!(serde_json::from_str::<ProfileCreateRequest>(
            r#"{"profileId":"profile_01JTEST","displayName":"Test profile","clientId":"client_01JTEST"}"#
        ).is_ok());
        for value in [
            r#"{"profileId":"profile_01JTEST","requestDigest":"legacy"}"#,
            r#"{"role":"PROFILE_VIEWER","reason":"grant","expectedMetadataVersion":1,"requestDigest":"legacy"}"#,
        ] {
            assert!(serde_json::from_str::<serde_json::Value>(value).is_ok());
        }
        assert!(
            serde_json::from_str::<ProfileCreateRequest>(
                r#"{"profileId":"profile_01JTEST","requestDigest":"legacy"}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<ProfileGrantRequest>(r#"{"role":"PROFILE_VIEWER","reason":"grant","expectedMetadataVersion":1,"requestDigest":"legacy"}"#).is_err());
    }

    #[test]
    fn profile_grant_role_remains_application_validated() {
        let value = r#"{"role":"FUTURE_UNKNOWN","reason":"still reaches application validation","expectedMetadataVersion":1}"#;
        assert!(serde_json::from_str::<ProfileGrantRequest>(value).is_ok());
    }

    #[test]
    fn generation_contract_keeps_artifact_digests_but_rejects_command_digest() {
        let valid = r#"{"generationId":"generation_01JTEST","objectKey":"profiles/v1/generation.enc","metadataDigest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","containerDigest":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#;
        assert!(serde_json::from_str::<RegisterGenerationRequest>(valid).is_ok());
        let legacy = r#"{"generationId":"generation_01JTEST","objectKey":"profiles/v1/generation.enc","metadataDigest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","containerDigest":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","requestDigest":"legacy"}"#;
        assert!(serde_json::from_str::<RegisterGenerationRequest>(legacy).is_err());
    }

    #[test]
    fn lone_unsynced_witness_has_no_candidate_or_put_authority() {
        let body = json!({
            "baseGenerationId": "generation_base",
            "coordinatorSessionId": "session_current",
            "coordinatorFencingToken": "fence_current",
            "coordinatorEpoch": 8
        });
        assert!(
            serde_json::from_value::<BridgeGenerationLocalUnsyncedRetryDecisionRequest>(
                body.clone()
            )
            .is_ok()
        );
        for field in [
            "generationId",
            "objectKey",
            "containerDigest",
            "oldFence",
            "deviceId",
        ] {
            let mut foreign = body.clone();
            foreign[field] = json!("forbidden");
            assert!(
                serde_json::from_value::<BridgeGenerationLocalUnsyncedRetryDecisionRequest>(
                    foreign
                )
                .is_err()
            );
        }
    }

    #[test]
    fn retry_decision_requires_fresh_witness_and_never_returns_upload_authority() {
        let request = json!({
            "attempt": {
                "baseGenerationId": "generation_base",
                "generationId": "generation_next",
                "objectKey": "tenants/t/profiles/p/generations/generation_next.bpgc",
                "metadataDigest": "a".repeat(64),
                "containerDigest": "b".repeat(64),
                "containerBytes": 1024
            },
            "coordinatorSessionId": "session_fresh",
            "coordinatorFencingToken": "fence_fresh",
            "coordinatorEpoch": 4
        });
        assert!(
            serde_json::from_value::<BridgeGenerationSuccessorRetryDecisionRequest>(
                request.clone()
            )
            .is_ok()
        );
        for forbidden in [
            "expectedProfileVersion",
            "deviceId",
            "signedUploadUrl",
            "oldFence",
        ] {
            let mut invalid = request.clone();
            invalid[forbidden] = json!("untrusted");
            assert!(
                serde_json::from_value::<BridgeGenerationSuccessorRetryDecisionRequest>(invalid)
                    .is_err()
            );
        }
        assert!(
            serde_json::from_value::<BridgeGenerationSuccessorRetryDecisionResponse>(json!({
                "verdict": "NOT_APPLIED_RETRYABLE"
            }))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<BridgeGenerationSuccessorRetryDecisionResponse>(json!({
                "verdict": "NOT_APPLIED_RETRYABLE", "signedUploadUrl": "forbidden"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<BridgeGenerationSuccessorRetryDecisionResponse>(json!({
                "verdict": "UNKNOWN"
            }))
            .is_err()
        );
    }

    #[test]
    fn successor_observation_does_not_accept_fence_session_or_server_write_authority() {
        let exact = json!({
            "baseGenerationId": "generation_bridge_base_01",
            "generationId": "generation_bridge_next_01",
            "objectKey": "tenants/tenant_bridge_01/profiles/profile_bridge_01/generations/generation_bridge_next_01.bpgc",
            "metadataDigest": "a".repeat(64),
            "containerDigest": "b".repeat(64),
            "containerBytes": 4096
        });
        assert!(
            serde_json::from_value::<BridgeGenerationSuccessorObserveRequest>(exact.clone())
                .is_ok()
        );
        for forbidden in [
            "coordinatorSessionId",
            "coordinatorFencingToken",
            "coordinatorEpoch",
            "expectedProfileVersion",
            "actorId",
            "deviceId",
            "signedUploadUrl",
        ] {
            let mut invalid = exact.clone();
            invalid[forbidden] = json!("untrusted");
            assert!(
                serde_json::from_value::<BridgeGenerationSuccessorObserveRequest>(invalid).is_err()
            );
        }
        assert!(
            serde_json::from_value::<BridgeGenerationSuccessorObserveResponse>(json!({
                "activeExact": true,
                "expectedProfileVersion": 7
            }))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<BridgeGenerationSuccessorObserveResponse>(json!({
                "activeExact": false
            }))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<BridgeGenerationSuccessorObserveResponse>(json!({
                "activeExact": true,
                "accessToken": "do-not-return"
            }))
            .is_err()
        );
    }

    #[test]
    fn bridge_successor_request_is_metadata_only_and_rejects_server_authority_fields() {
        let base = r#"{
            "baseGenerationId":"generation_bridge_base_01",
            "generationId":"generation_bridge_next_01",
            "objectKey":"tenants/tenant_bridge_01/profiles/profile_bridge_01/generations/generation_bridge_next_01.bpgc",
            "metadataDigest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "containerDigest":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "containerBytes":4096,
            "coordinatorSessionId":"session_bridge_01",
            "coordinatorFencingToken":"fence_bridge_01",
            "coordinatorEpoch":3
        }"#;
        assert!(serde_json::from_str::<BridgeProfileGenerationSuccessorRequest>(base).is_ok());
        for forbidden in [
            "tenantId",
            "actorId",
            "profileId",
            "deviceId",
            "expectedProfileVersion",
            "coordinatorVersion",
            "coordinatorSequence",
            "observedAt",
            "clientClock",
            "ciphertext",
            "container",
            "rawDek",
        ] {
            let tampered = base.replacen('}', &format!(r#", "{forbidden}": 1}}"#), 1);
            assert!(
                serde_json::from_str::<BridgeProfileGenerationSuccessorRequest>(&tampered).is_err(),
                "forbidden Bridge successor field unexpectedly accepted: {forbidden}"
            );
        }
    }

    #[test]
    fn bridge_successor_request_constructor_serializes_the_canonical_wire_shape()
    -> Result<(), Box<dyn std::error::Error>> {
        let request = BridgeProfileGenerationSuccessorRequest::new(
            "generation_bridge_base_01",
            "generation_bridge_next_01",
            "tenants/tenant_bridge_01/profiles/profile_bridge_01/generations/generation_bridge_next_01.bpgc",
            &"a".repeat(64),
            &"b".repeat(64),
            4096,
            "session_bridge_01",
            "fence_bridge_01",
            3,
        );
        let value = serde_json::to_value(request)?;
        assert_eq!(value["baseGenerationId"], "generation_bridge_base_01");
        assert_eq!(value["generationId"], "generation_bridge_next_01");
        assert_eq!(value["containerBytes"], 4096);
        assert_eq!(value["coordinatorSessionId"], "session_bridge_01");
        assert_eq!(value["coordinatorFencingToken"], "fence_bridge_01");
        assert_eq!(value["coordinatorEpoch"], 3);
        Ok(())
    }

    #[test]
    fn verified_upload_response_contains_no_capability() -> Result<(), Box<dyn std::error::Error>> {
        let json = serde_json::to_value(BridgeGenerationUploadCapabilityResponse::verified())?;
        assert_eq!(json["state"], "verified");
        assert!(json["method"].is_null());
        assert!(json["url"].is_null());
        assert_eq!(json["headers"], serde_json::json!([]));
        assert!(json["expiresSeconds"].is_null());
        Ok(())
    }

    #[test]
    fn wire_enums_and_nullable_projection_are_stable() -> Result<(), Box<dyn std::error::Error>> {
        let profile = serde_json::to_value(ProfileProjectionDto {
            profile_id: "profile_01JTEST".to_owned(),
            display_name: "Test profile".to_owned(),
            status: ProfileStatusDto::DirtyLocal,
            version: 7,
            metadata_version: 2,
            active_generation_id: None,
            linked_client_id: None,
            can_operate: false,
        })?;
        assert_eq!(profile["status"], "DIRTY_LOCAL");
        assert_eq!(profile["metadataVersion"], 2);
        assert!(profile.get("linkedClientId").is_some_and(Value::is_null));
        assert!(
            profile
                .get("activeGenerationId")
                .is_some_and(Value::is_null)
        );
        assert_eq!(profile["canOperate"], false);

        let mut current: ProfileProjectionDto = serde_json::from_value(profile)?;
        current.active_generation_id = Some("generation_01JTEST".to_owned());
        let current = serde_json::to_value(current)?;
        assert_eq!(current["activeGenerationId"], "generation_01JTEST");
        Ok(())
    }

    #[test]
    fn fragment_is_schema_authority_without_duplicate_operation_paths() {
        let document = openapi_fragment();
        assert_eq!(document["paths"], json!({}));
        let schemas = &document["components"]["schemas"];
        for name in [
            "ProfileProjectionDto",
            "ProfileCreateRequestDto",
            "ProfileGrantRequestDto",
            "GenerationProjectionDto",
            "RegisterGenerationRequest",
            "VerifyGenerationRequest",
            "ProfileGenerationVersionRequest",
            "QuarantineGenerationRequest",
        ] {
            assert!(schemas[name].is_object(), "missing schema {name}");
        }
        assert!(
            schemas["RegisterGenerationRequest"]["properties"]
                .get("metadataDigest")
                .is_some()
        );
        assert!(
            schemas["RegisterGenerationRequest"]["properties"]
                .get("requestDigest")
                .is_none()
        );
    }
}
