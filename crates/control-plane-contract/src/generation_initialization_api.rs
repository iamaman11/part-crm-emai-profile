use serde::{Deserialize, Serialize};

pub const INITIAL_GENERATION_PATH_TEMPLATE: &str =
    "/bridge/v1/tenants/{tenantId}/profiles/{profileId}/generation-initialization";

/// Exact writer authority for the first generation, issued by the same
/// Profile Coordinator as every subsequent generation. Actor/device are
/// supplied only by the authenticated machine session.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitialGenerationWriter {
    pub session_id: String,
    pub epoch: u64,
    pub fencing_token: String,
}

/// Closed v1 machine contract. Prepare is read-only; every mutation
/// requires the exact retained Coordinator writer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum InitialGenerationRequest {
    Prepare {
        generation_id: String,
        expected_profile_version: u64,
    },
    WriteAdmission {
        generation_id: String,
        expected_profile_version: u64,
        writer: InitialGenerationWriter,
        plaintext_digest: String,
    },
    UploadCapability {
        generation_id: String,
        expected_profile_version: u64,
        writer: InitialGenerationWriter,
        metadata_digest: String,
        container_digest: String,
        container_bytes: u64,
    },
    Commit {
        generation_id: String,
        expected_profile_version: u64,
        writer: InitialGenerationWriter,
        metadata_digest: String,
        container_digest: String,
        container_bytes: u64,
    },
}

impl InitialGenerationRequest {
    #[must_use]
    pub const fn writer(&self) -> Option<&InitialGenerationWriter> {
        match self {
            Self::Prepare { .. } => None,
            Self::WriteAdmission { writer, .. }
            | Self::UploadCapability { writer, .. }
            | Self::Commit { writer, .. } => Some(writer),
        }
    }

    #[must_use]
    pub fn generation_id(&self) -> &str {
        match self {
            Self::Prepare { generation_id, .. }
            | Self::WriteAdmission { generation_id, .. }
            | Self::UploadCapability { generation_id, .. }
            | Self::Commit { generation_id, .. } => generation_id,
        }
    }
    #[must_use]
    pub const fn expected_profile_version(&self) -> u64 {
        match self {
            Self::Prepare {
                expected_profile_version,
                ..
            }
            | Self::WriteAdmission {
                expected_profile_version,
                ..
            }
            | Self::UploadCapability {
                expected_profile_version,
                ..
            }
            | Self::Commit {
                expected_profile_version,
                ..
            } => *expected_profile_version,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum InitialGenerationPrepared {
    Initialize {
        generation_id: String,
        expected_profile_version: u64,
    },
    Launch {
        launch: crate::profile_launch_api::ProfileLaunchProjection,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitialGenerationCommitted {
    pub generation_id: String,
    pub profile_version: u64,
    pub replayed: bool,
}

#[cfg(test)]
mod tests {
    use super::InitialGenerationRequest;

    #[test]
    fn first_generation_mutations_require_exact_writer_fields() {
        let missing = r#"{"operation":"writeAdmission","generationId":"generation_01","expectedProfileVersion":1,"plaintextDigest":"digest"}"#;
        assert!(serde_json::from_str::<InitialGenerationRequest>(missing).is_err());
        let present = r#"{"operation":"writeAdmission","generationId":"generation_01","expectedProfileVersion":1,"plaintextDigest":"digest","writer":{"sessionId":"session_01","epoch":1,"fencingToken":"fence_01"}}"#;
        assert!(serde_json::from_str::<InitialGenerationRequest>(present).is_ok());
        let prepare =
            r#"{"operation":"prepare","generationId":"generation_01","expectedProfileVersion":1}"#;
        assert!(serde_json::from_str::<InitialGenerationRequest>(prepare).is_ok());
    }
}
