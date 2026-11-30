use core::fmt;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

pub const BRIDGE_PROFILE_GENERATION_DOWNLOAD_CAPABILITY_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-reopen/download-capability";
/// Read-only historical *candidate*, not a WORKING certificate or recovery grant.
pub const BRIDGE_PROFILE_GENERATION_PREDECESSOR_DOWNLOAD_PATH_TEMPLATE: &str = "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-working-candidate/download-capability";
pub const GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS: u32 = 300;

fn false_value(value: &bool) -> bool {
    !*value
}

pub const BRIDGE_PROFILE_GENERATION_WORKING_PROOF_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-working-candidate/certify";

/// Sent ONLY after an independently observed, cleanly stopped real Camoufox
/// cold launch and post-close reauthorization under the SAME CURRENT lease.
/// The server always selects and authenticates predecessor/CURRENT itself.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationWorkingProofRequest {
    current_generation_id: String,
    predecessor_generation_id: String,
    metadata_prelude_hex: String,
    runtime_inventory_sha256: String,
    native_snapshot_sha256: String,
    native_browser_witness_sha256: String,
    coordinator_session_id: String,
    coordinator_fencing_token: String,
    coordinator_epoch: u64,
}

impl BridgeGenerationWorkingProofRequest {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        current_generation_id: impl Into<String>,
        predecessor_generation_id: impl Into<String>,
        metadata_prelude_hex: impl Into<String>,
        runtime_inventory_sha256: impl Into<String>,
        native_snapshot_sha256: impl Into<String>,
        native_browser_witness_sha256: impl Into<String>,
        coordinator_session_id: impl Into<String>,
        coordinator_fencing_token: impl Into<String>,
        coordinator_epoch: u64,
    ) -> Self {
        Self {
            current_generation_id: current_generation_id.into(),
            predecessor_generation_id: predecessor_generation_id.into(),
            metadata_prelude_hex: metadata_prelude_hex.into(),
            runtime_inventory_sha256: runtime_inventory_sha256.into(),
            native_snapshot_sha256: native_snapshot_sha256.into(),
            native_browser_witness_sha256: native_browser_witness_sha256.into(),
            coordinator_session_id: coordinator_session_id.into(),
            coordinator_fencing_token: coordinator_fencing_token.into(),
            coordinator_epoch,
        }
    }

    #[must_use]
    pub fn current_generation_id(&self) -> &str {
        &self.current_generation_id
    }
    #[must_use]
    pub fn predecessor_generation_id(&self) -> &str {
        &self.predecessor_generation_id
    }
    #[must_use]
    pub fn metadata_prelude_hex(&self) -> &str {
        &self.metadata_prelude_hex
    }
    #[must_use]
    pub fn runtime_inventory_sha256(&self) -> &str {
        &self.runtime_inventory_sha256
    }
    #[must_use]
    pub fn native_snapshot_sha256(&self) -> &str {
        &self.native_snapshot_sha256
    }
    #[must_use]
    pub fn native_browser_witness_sha256(&self) -> &str {
        &self.native_browser_witness_sha256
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

/// Machine request for authoritative reopen. Generation identity and object metadata are
/// intentionally absent: the server re-reads the one active VERIFIED generation from Catalog.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationDownloadCapabilityRequest {
    coordinator_session_id: String,
    coordinator_fencing_token: String,
    coordinator_epoch: u64,
    /// Read-only server-confirmed CURRENT, without a browser-session lease.
    #[serde(default, skip_serializing_if = "false_value")]
    local_restore: bool,
}

impl BridgeGenerationDownloadCapabilityRequest {
    #[must_use]
    pub fn new(
        coordinator_session_id: impl Into<String>,
        coordinator_fencing_token: impl Into<String>,
        coordinator_epoch: u64,
    ) -> Self {
        Self {
            coordinator_session_id: coordinator_session_id.into(),
            coordinator_fencing_token: coordinator_fencing_token.into(),
            coordinator_epoch,
            local_restore: false,
        }
    }

    /// The browser is closed and the exact local CURRENT is absent. The
    /// Worker independently checks actor/profile/device access and selects
    /// the sole verified cloud CURRENT; no caller generation selector exists.
    #[must_use]
    pub fn local_restore() -> Self {
        Self {
            coordinator_session_id: String::new(),
            coordinator_fencing_token: String::new(),
            coordinator_epoch: 0,
            local_restore: true,
        }
    }

    #[must_use]
    pub const fn is_local_restore(&self) -> bool {
        self.local_restore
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

/// Descriptor-bound short-lived R2 GET capability. The signed URL is bearer material: it is
/// intentionally not Clone, is redacted from Debug, and is zeroized when this transport DTO is
/// dropped. A validated Bridge adapter may transfer the same allocation with `take_url` only after
/// all non-secret response fields have been checked fail-closed.
#[derive(Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationDownloadCapabilityResponse {
    generation_id: String,
    object_key: String,
    metadata_digest: String,
    container_digest: String,
    container_bytes: u64,
    method: String,
    url: String,
    expires_seconds: u32,
}

impl BridgeGenerationDownloadCapabilityResponse {
    #[must_use]
    pub fn new(
        generation_id: impl Into<String>,
        object_key: impl Into<String>,
        metadata_digest: impl Into<String>,
        container_digest: impl Into<String>,
        container_bytes: u64,
        url: impl Into<String>,
        expires_seconds: u32,
    ) -> Self {
        Self {
            generation_id: generation_id.into(),
            object_key: object_key.into(),
            metadata_digest: metadata_digest.into(),
            container_digest: container_digest.into(),
            container_bytes,
            method: "GET".to_owned(),
            url: url.into(),
            expires_seconds,
        }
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
    pub fn method(&self) -> &str {
        &self.method
    }

    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    #[must_use]
    pub const fn expires_seconds(&self) -> u32 {
        self.expires_seconds
    }

    #[must_use]
    pub fn take_url(&mut self) -> String {
        core::mem::take(&mut self.url)
    }
}

impl fmt::Debug for BridgeGenerationDownloadCapabilityResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BridgeGenerationDownloadCapabilityResponse")
            .field("generation_id", &self.generation_id)
            .field("object_key", &self.object_key)
            .field("metadata_digest", &self.metadata_digest)
            .field("container_digest", &self.container_digest)
            .field("container_bytes", &self.container_bytes)
            .field("method", &self.method)
            .field("url", &"[REDACTED]")
            .field("expires_seconds", &self.expires_seconds)
            .finish()
    }
}

impl Drop for BridgeGenerationDownloadCapabilityResponse {
    fn drop(&mut self) {
        self.url.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BridgeGenerationDownloadCapabilityRequest, BridgeGenerationDownloadCapabilityResponse,
        GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS,
    };

    #[test]
    fn local_current_restore_is_explicit_and_never_selects_a_generation()
    -> Result<(), Box<dyn std::error::Error>> {
        let download = BridgeGenerationDownloadCapabilityRequest::local_restore();
        let value = serde_json::to_value(&download)?;
        assert_eq!(value["localRestore"], true);
        assert_eq!(value["coordinatorSessionId"], "");
        assert_eq!(value["coordinatorFencingToken"], "");
        assert_eq!(value["coordinatorEpoch"], 0);
        assert!(value.get("generationId").is_none());
        assert!(value.get("objectKey").is_none());
        let decoded: BridgeGenerationDownloadCapabilityRequest = serde_json::from_value(value)?;
        assert!(decoded.is_local_restore());

        let original =
            BridgeGenerationDownloadCapabilityRequest::new("session_original", "fence_original", 2);
        assert!(
            serde_json::to_value(original)?
                .get("localRestore")
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn request_contains_no_generation_or_object_selection() -> Result<(), Box<dyn std::error::Error>>
    {
        let request = BridgeGenerationDownloadCapabilityRequest::new(
            "session_reopen_01",
            "fence_reopen_01",
            4,
        );
        let value = serde_json::to_value(&request)?;
        assert_eq!(value["coordinatorSessionId"], "session_reopen_01");
        for forbidden in [
            "tenantId",
            "profileId",
            "deviceId",
            "generationId",
            "objectKey",
            "metadataDigest",
            "containerDigest",
            "containerBytes",
            "rootKeyVersion",
            "serverVersion",
            "clientClock",
        ] {
            assert!(
                value.get(forbidden).is_none(),
                "forbidden selection field: {forbidden}"
            );
        }
        Ok(())
    }

    #[test]
    fn request_rejects_unknown_generation_selection_fields() {
        for body in [
            r#"{"coordinatorSessionId":"session_reopen_01","coordinatorFencingToken":"fence_reopen_01","coordinatorEpoch":4,"generationId":"generation_stale_01"}"#,
            r#"{"coordinatorSessionId":"session_reopen_01","coordinatorFencingToken":"fence_reopen_01","coordinatorEpoch":4,"clientClock":123}"#,
        ] {
            assert!(
                serde_json::from_str::<BridgeGenerationDownloadCapabilityRequest>(body).is_err()
            );
        }
    }

    #[test]
    fn response_is_explicit_exact_descriptor_and_get_capability()
    -> Result<(), Box<dyn std::error::Error>> {
        let response = BridgeGenerationDownloadCapabilityResponse::new(
            "generation_reopen_01",
            "tenants/tenant_reopen_01/profiles/profile_reopen_01/generations/generation_reopen_01.bpgc",
            "a".repeat(64),
            "b".repeat(64),
            4096,
            "https://example.invalid/signed",
            GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS,
        );
        let value = serde_json::to_value(&response)?;
        assert_eq!(value["method"], "GET");
        assert_eq!(value["containerBytes"], 4096);
        assert_eq!(value["generationId"], "generation_reopen_01");
        assert_eq!(
            value["expiresSeconds"],
            GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS
        );
        Ok(())
    }

    #[test]
    fn download_capability_response_redacts_bearer_url() {
        let mut response = BridgeGenerationDownloadCapabilityResponse::new(
            "generation_reopen_redaction_01",
            "tenants/tenant_reopen_redaction_01/profiles/profile_reopen_redaction_01/generations/generation_reopen_redaction_01.bpgc",
            "a".repeat(64),
            "b".repeat(64),
            4096,
            "https://example.invalid/object?X-Amz-Signature=SECRET_DOWNLOAD_SENTINEL",
            GENERATION_DOWNLOAD_CAPABILITY_MAX_EXPIRES_SECONDS,
        );
        let debug = format!("{response:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("SECRET_DOWNLOAD_SENTINEL"));
        assert!(response.url().contains("SECRET_DOWNLOAD_SENTINEL"));
        let transferred = response.take_url();
        assert!(transferred.contains("SECRET_DOWNLOAD_SENTINEL"));
        assert!(response.url().is_empty());
    }

}
