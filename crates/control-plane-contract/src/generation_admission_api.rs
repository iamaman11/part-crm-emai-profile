use serde::{Deserialize, Serialize};

pub const BRIDGE_GENERATION_WRITE_ADMISSION_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-successor/write-admission";

/// Canonical machine request for exact, content-bound writer admission.
/// Tenant, actor, Profile and device identity are path/auth-derived; no
/// encryption key, nonce or secret is ever issued.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationWriteAdmissionRequest {
    base_generation_id: String,
    generation_id: String,
    plaintext_digest: String,
    coordinator_session_id: String,
    coordinator_fencing_token: String,
    coordinator_epoch: u64,
}

impl BridgeGenerationWriteAdmissionRequest {
    #[must_use]
    pub fn new(
        base_generation_id: impl Into<String>,
        generation_id: impl Into<String>,
        plaintext_digest: impl Into<String>,
        coordinator_session_id: impl Into<String>,
        coordinator_fencing_token: impl Into<String>,
        coordinator_epoch: u64,
    ) -> Self {
        Self {
            base_generation_id: base_generation_id.into(),
            generation_id: generation_id.into(),
            plaintext_digest: plaintext_digest.into(),
            coordinator_session_id: coordinator_session_id.into(),
            coordinator_fencing_token: coordinator_fencing_token.into(),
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
    pub fn plaintext_digest(&self) -> &str {
        &self.plaintext_digest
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

/// Non-secret, exact writer-admission verdict from the existing Worker owner.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeGenerationWriteAdmissionResponse {
    admitted: bool,
}

impl BridgeGenerationWriteAdmissionResponse {
    #[must_use]
    pub const fn approved() -> Self {
        Self { admitted: true }
    }

    #[must_use]
    pub const fn admitted(&self) -> bool {
        self.admitted
    }
}

#[cfg(test)]
mod tests {
    use super::{BridgeGenerationWriteAdmissionRequest, BridgeGenerationWriteAdmissionResponse};

    #[test]
    fn request_constructor_exposes_only_canonical_machine_inputs() {
        let request = BridgeGenerationWriteAdmissionRequest::new(
            "generation_key_base_01",
            "generation_key_next_01",
            "aa".repeat(32),
            "session_key_01",
            "fence_key_01",
            3,
        );
        assert_eq!(request.base_generation_id(), "generation_key_base_01");
        assert_eq!(request.generation_id(), "generation_key_next_01");
        assert_eq!(request.plaintext_digest(), "aa".repeat(32));
        assert_eq!(request.coordinator_session_id(), "session_key_01");
        assert_eq!(request.coordinator_fencing_token(), "fence_key_01");
        assert_eq!(request.coordinator_epoch(), 3);
    }

    #[test]
    fn request_rejects_caller_selected_trusted_state() {
        let base = r#"{
            "baseGenerationId":"generation_key_base_01",
            "generationId":"generation_key_next_01",
            "plaintextDigest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "coordinatorSessionId":"session_key_01",
            "coordinatorFencingToken":"fence_key_01",
            "coordinatorEpoch":3
        }"#;
        assert!(serde_json::from_str::<BridgeGenerationWriteAdmissionRequest>(base).is_ok());
        for forbidden in [
            "tenantId",
            "actorId",
            "profileId",
            "deviceId",
            "rootKeyVersion",
            "keyId",
            "expectedProfileVersion",
            "coordinatorVersion",
            "coordinatorSequence",
            "observedAt",
            "clientClock",
        ] {
            let tampered = base.replacen('}', &format!(r#", "{forbidden}": 1}}"#), 1);
            assert!(
                serde_json::from_str::<BridgeGenerationWriteAdmissionRequest>(&tampered).is_err(),
                "caller-selected trusted field unexpectedly accepted: {forbidden}"
            );
        }
    }

    #[test]
    fn writer_admission_is_strictly_non_secret_and_fail_closed()
    -> Result<(), Box<dyn std::error::Error>> {
        let response = BridgeGenerationWriteAdmissionResponse::approved();
        assert!(response.admitted());
        assert_eq!(serde_json::to_string(&response)?, r#"{"admitted":true}"#);
        assert!(
            !serde_json::from_str::<BridgeGenerationWriteAdmissionResponse>(
                r#"{"admitted":true,"dekHex":"abcd"}"#
            )
            .is_ok()
        );
        let denied: BridgeGenerationWriteAdmissionResponse =
            serde_json::from_str(r#"{"admitted":false}"#)?;
        assert!(!denied.admitted());
        Ok(())
    }
}
