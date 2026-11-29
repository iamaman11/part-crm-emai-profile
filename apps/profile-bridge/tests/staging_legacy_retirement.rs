//! Deliberately ignored, staging-only physical admission of historical exact objects.
//! This is a test binary, not an installed Bridge command, browser URI or R2 cleaner.
//! The existing Worker D1 journal and minute executor own every destructive effect.

use control_plane_contract::profile_generation_api::{
    BRIDGE_PROFILE_STAGING_LEGACY_RETIREMENT_PATH_TEMPLATE, BridgeCurrentColdRetirementResponse,
    BridgeStagingLegacyRetirementRequest,
};
use profile_bridge::shipping_control_plane::{
    MachineHttpMethod, MachineHttpPort, MachineHttpResponse,
};
use profile_platform_primitives::{CorrelationId, GenerationId, ProfileId, TenantId};
use serde::Deserialize;
#[cfg(windows)]
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const MAX_MANIFEST_BYTES: usize = 65_536;
const MAX_EXACT_OBJECTS: usize = 64;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExactManifest {
    schema_version: u8,
    tenant_id: String,
    entries: Vec<ExactEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExactEntry {
    profile_id: String,
    request: BridgeStagingLegacyRetirementRequest,
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn parse_exact_manifest(
    bytes: &[u8],
    bound_tenant: &TenantId,
) -> Result<ExactManifest, &'static str> {
    if bytes.is_empty() || bytes.len() > MAX_MANIFEST_BYTES {
        return Err("exact manifest size out of bounds");
    }
    let manifest: ExactManifest =
        serde_json::from_slice(bytes).map_err(|_| "invalid exact manifest JSON")?;
    if manifest.schema_version != 1
        || TenantId::parse(&manifest.tenant_id).map_err(|_| "invalid tenant")? != *bound_tenant
        || manifest.entries.is_empty()
        || manifest.entries.len() > MAX_EXACT_OBJECTS
    {
        return Err("invalid exact manifest scope");
    }
    let mut unique = HashSet::new();
    for entry in &manifest.entries {
        ProfileId::parse(&entry.profile_id).map_err(|_| "invalid profile")?;
        let old = GenerationId::parse(&entry.request.old_generation_id)
            .map_err(|_| "invalid old generation")?;
        let current = GenerationId::parse(&entry.request.current_generation_id)
            .map_err(|_| "invalid CURRENT generation")?;
        if old == current
            || entry.request.expected_profile_version == 0
            || entry.request.expected_profile_version >= i64::MAX as u64
            || !valid_digest(&entry.request.old_metadata_digest)
            || !valid_digest(&entry.request.old_container_digest)
            || !valid_digest(&entry.request.current_metadata_digest)
            || !valid_digest(&entry.request.current_container_digest)
            || entry.request.old_object_key.is_empty()
            || entry.request.current_object_key.is_empty()
            || entry.request.old_object_key == entry.request.current_object_key
            || !unique.insert((
                entry.profile_id.as_str(),
                entry.request.old_generation_id.as_str(),
            ))
        {
            return Err("invalid or duplicated exact object pair");
        }
    }
    Ok(manifest)
}

/// One request per immutable object, with a distinct signed correlation.
/// A refusal, transport uncertainty or unexpected response stops the batch.
/// There is no local R2 DELETE and no client-side interpretation of a grant.
fn admit_exact<T: MachineHttpPort>(
    manifest: &ExactManifest,
    transport: &mut T,
    correlation_prefix: &str,
) -> Result<usize, &'static str> {
    for (index, entry) in manifest.entries.iter().enumerate() {
        let path = BRIDGE_PROFILE_STAGING_LEGACY_RETIREMENT_PATH_TEMPLATE
            .replace("{tenantId}", &manifest.tenant_id)
            .replace("{profileId}", &entry.profile_id);
        let correlation = CorrelationId::parse(format!("{correlation_prefix}_{index}"))
            .map_err(|_| "invalid correlation")?;
        let body = serde_json::to_vec(&entry.request).map_err(|_| "invalid request")?;
        let response = transport
            .request(
                MachineHttpMethod::PostJson,
                &path,
                &correlation,
                Some(&body),
            )
            .map_err(|_| "signed admission response unknown; stop")?;
        if response.status() != 200
            || response.body().len() > 1_024
            || !matches!(
                serde_json::from_slice::<BridgeCurrentColdRetirementResponse>(response.body()),
                Ok(BridgeCurrentColdRetirementResponse { admitted: true })
            )
        {
            return Err("exact staging admission rejected; stop");
        }
        eprintln!("STAGING_LEGACY_ADMISSION_RECEIPTS={}", index + 1);
    }
    Ok(manifest.entries.len())
}

#[cfg(windows)]
#[test]
#[ignore = "requires separate authorization for the exact STAGING manifest and fresh D1/R2 preflight"]
fn physically_admit_authorized_staging_legacy_objects() -> Result<(), Box<dyn std::error::Error>> {
    use profile_bridge::windows_device_application::{
        WindowsDeviceApplication, WindowsDeviceApplicationBinding,
    };
    use std::fmt::Write as _;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    // A user's normal browser and installed Bridge have no access to this
    // path. The caller must explicitly supply a bounded, separately approved
    // manifest digest for this single physical test invocation.
    let manifest_path = PathBuf::from(
        std::env::var_os("PROFILE_BRIDGE_TEST_STAGING_RETIREMENT_MANIFEST")
            .ok_or("missing exact STAGING retirement manifest path")?,
    );
    if !manifest_path.is_absolute() {
        return Err("exact manifest path must be absolute".into());
    }
    let metadata = std::fs::metadata(&manifest_path)?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES as u64 {
        return Err("exact manifest is not a bounded regular file".into());
    }
    let bytes = std::fs::read(&manifest_path)?;
    let expected_digest = std::env::var("PROFILE_BRIDGE_TEST_STAGING_RETIREMENT_APPROVED_SHA256")?;
    let mut actual_digest = String::with_capacity(64);
    for byte in Sha256::digest(&bytes).iter() {
        write!(&mut actual_digest, "{byte:02x}")?;
    }
    if !valid_digest(&expected_digest) || expected_digest != actual_digest {
        return Err("exact manifest has not been approved for this physical invocation".into());
    }
    let binding = WindowsDeviceApplicationBinding::open(&PathBuf::from(
        std::env::var_os("PROFILE_BRIDGE_TEST_STAGING_RETIREMENT_BINDING")
            .ok_or("missing existing CNG device binding")?,
    ))?;
    let manifest = parse_exact_manifest(&bytes, binding.tenant_id())?;
    let app = WindowsDeviceApplication::from_system("https://staging.alegria.by", binding)?;
    let mut transport = app.transport();
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let prefix = format!("corr_staging_legacy_{}_{}", std::process::id(), now);
    let admitted = admit_exact(&manifest, &mut transport, &prefix)?;
    eprintln!("STAGING_LEGACY_ADMISSION_ACCEPTED={admitted}; R2_ABSENCE_NOT_YET_PROVEN");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bridge_domain::BridgePortError;

    struct FakeTransport {
        calls: Vec<(String, String)>,
        responses: Vec<MachineHttpResponse>,
    }

    impl MachineHttpPort for FakeTransport {
        type Error = BridgePortError;

        fn request(
            &mut self,
            method: MachineHttpMethod,
            path: &str,
            correlation: &CorrelationId,
            body: Option<&[u8]>,
        ) -> Result<MachineHttpResponse, Self::Error> {
            assert_eq!(method, MachineHttpMethod::PostJson);
            assert!(body.is_some());
            self.calls
                .push((path.to_owned(), correlation.as_str().to_owned()));
            if self.responses.is_empty() {
                return Err(BridgePortError::Unavailable);
            }
            Ok(self.responses.remove(0))
        }
    }

    fn fixture() -> Result<Vec<u8>, serde_json::Error> {
        let sha = "a".repeat(64);
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1,
            "tenantId": "tenant_test01",
            "entries": [{
                "profileId": "profile_test01",
                "request": {
                    "oldGenerationId": "generation_old01",
                    "oldObjectKey": "tenant_test01/profile_test01/old",
                    "oldMetadataDigest": sha.clone(),
                    "oldContainerDigest": sha.clone(),
                    "currentGenerationId": "generation_new01",
                    "currentObjectKey": "tenant_test01/profile_test01/current",
                    "currentMetadataDigest": sha.clone(),
                    "currentContainerDigest": sha,
                    "expectedProfileVersion": 3
                }
            }]
        }))
    }

    #[test]
    fn exact_manifest_rejects_foreign_tenant_and_duplicate_retirement()
    -> Result<(), Box<dyn std::error::Error>> {
        let bytes = fixture()?;
        let foreign = TenantId::parse("tenant_foreign01")?;
        assert!(parse_exact_manifest(&bytes, &foreign).is_err());
        let tenant = TenantId::parse("tenant_test01")?;
        let mut document: serde_json::Value = serde_json::from_slice(&bytes)?;
        let duplicated = document["entries"][0].clone();
        document["entries"]
            .as_array_mut()
            .ok_or("missing entries")?
            .push(duplicated);
        assert!(parse_exact_manifest(&serde_json::to_vec(&document)?, &tenant).is_err());
        document["entries"]
            .as_array_mut()
            .ok_or("missing entries")?
            .truncate(1);
        document["entries"][0]["request"]["currentGenerationId"] =
            document["entries"][0]["request"]["oldGenerationId"].clone();
        assert!(parse_exact_manifest(&serde_json::to_vec(&document)?, &tenant).is_err());
        Ok(())
    }

    #[test]
    fn exact_admission_stops_on_refusal_without_sending_later_objects()
    -> Result<(), Box<dyn std::error::Error>> {
        let tenant = TenantId::parse("tenant_test01")?;
        let manifest = parse_exact_manifest(&fixture()?, &tenant)?;
        let mut refusal = FakeTransport {
            calls: vec![],
            responses: vec![MachineHttpResponse::new(409, b"{}".to_vec())],
        };
        assert!(admit_exact(&manifest, &mut refusal, "corr_staging_test").is_err());
        assert_eq!(refusal.calls.len(), 1);
        assert!(refusal.calls[0].0.contains("/profiles/profile_test01/"));

        let mut accepted = FakeTransport {
            calls: vec![],
            responses: vec![MachineHttpResponse::new(
                200,
                br#"{"admitted":true}"#.to_vec(),
            )],
        };
        assert_eq!(
            admit_exact(&manifest, &mut accepted, "corr_staging_test"),
            Ok(1)
        );
        assert_eq!(accepted.calls.len(), 1);
        Ok(())
    }
}
