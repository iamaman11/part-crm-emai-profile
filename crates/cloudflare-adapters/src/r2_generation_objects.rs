use application_ports::generation_objects::{
    GenerationObjectCatalogReference, GenerationObjectDescriptor,
    GenerationObjectDescriptorReadPort, GenerationObjectDescriptorVerifyPort,
    GenerationObjectExactVerifyPort, GenerationObjectUploadOutcome, GenerationObjectUploadPort,
    ImmutableGenerationObject,
};
use application_ports::generations::{GenerationPortError, GenerationPortErrorClass};
use profile_platform_primitives::TenantScope;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use worker::{Bucket, Conditional, Object};

pub(crate) const META_TENANT_ID: &str = "profile-platform-tenant-id";
pub(crate) const META_PROFILE_ID: &str = "profile-platform-profile-id";
pub(crate) const META_GENERATION_ID: &str = "profile-platform-generation-id";
pub(crate) const META_METADATA_DIGEST: &str = "profile-platform-metadata-sha256";
pub(crate) const META_CONTAINER_DIGEST: &str = "profile-platform-container-sha256";

pub struct R2GenerationObjects {
    bucket: Bucket,
}

impl R2GenerationObjects {
    #[must_use]
    pub const fn new(bucket: Bucket) -> Self {
        Self { bucket }
    }

    fn descriptor_from_object(
        object: &ImmutableGenerationObject<'_>,
    ) -> Result<GenerationObjectDescriptor, GenerationPortError> {
        let container_bytes =
            u64::try_from(object.container().len()).map_err(|_| integrity_failure())?;
        Ok(GenerationObjectDescriptor::new(
            object.profile_id().clone(),
            object.generation_id().clone(),
            object.object_key(),
            object.metadata_digest(),
            object.container_digest(),
            container_bytes,
        ))
    }

    fn validate_descriptor(
        scope: &TenantScope,
        descriptor: &GenerationObjectDescriptor,
    ) -> Result<(), GenerationPortError> {
        if descriptor.container_bytes() == 0
            || !is_sha256_hex(descriptor.metadata_digest())
            || !is_sha256_hex(descriptor.container_digest())
        {
            return Err(integrity_failure());
        }
        let canonical = canonical_object_key(
            scope,
            descriptor.profile_id().as_str(),
            descriptor.generation_id().as_str(),
        );
        if descriptor.object_key() != canonical {
            return Err(integrity_failure());
        }
        Ok(())
    }

    fn validate_reference(
        scope: &TenantScope,
        reference: &GenerationObjectCatalogReference,
    ) -> Result<(), GenerationPortError> {
        if !is_sha256_hex(reference.metadata_digest())
            || !is_sha256_hex(reference.container_digest())
        {
            return Err(integrity_failure());
        }
        let canonical = canonical_object_key(
            scope,
            reference.profile_id().as_str(),
            reference.generation_id().as_str(),
        );
        if reference.object_key() != canonical {
            return Err(integrity_failure());
        }
        Ok(())
    }

    fn validate_object(
        scope: &TenantScope,
        object: &ImmutableGenerationObject<'_>,
    ) -> Result<GenerationObjectDescriptor, GenerationPortError> {
        let descriptor = Self::descriptor_from_object(object)?;
        Self::validate_descriptor(scope, &descriptor)?;
        let actual_container_digest = sha256_hex(object.container());
        if actual_container_digest != descriptor.container_digest() {
            return Err(integrity_failure());
        }
        Ok(descriptor)
    }

    fn custom_metadata(
        scope: &TenantScope,
        descriptor: &GenerationObjectDescriptor,
    ) -> HashMap<String, String> {
        HashMap::from([
            (
                META_TENANT_ID.to_owned(),
                scope.tenant_id().as_str().to_owned(),
            ),
            (
                META_PROFILE_ID.to_owned(),
                descriptor.profile_id().as_str().to_owned(),
            ),
            (
                META_GENERATION_ID.to_owned(),
                descriptor.generation_id().as_str().to_owned(),
            ),
            (
                META_METADATA_DIGEST.to_owned(),
                descriptor.metadata_digest().to_owned(),
            ),
            (
                META_CONTAINER_DIGEST.to_owned(),
                descriptor.container_digest().to_owned(),
            ),
        ])
    }

    async fn head_descriptor(
        &self,
        scope: &TenantScope,
        descriptor: &GenerationObjectDescriptor,
    ) -> Result<Option<Object>, GenerationPortError> {
        Self::validate_descriptor(scope, descriptor)?;
        self.bucket
            .head(descriptor.object_key())
            .await
            .map_err(|_| dependency_unavailable())
    }

    async fn head_reference(
        &self,
        scope: &TenantScope,
        reference: &GenerationObjectCatalogReference,
    ) -> Result<Option<Object>, GenerationPortError> {
        Self::validate_reference(scope, reference)?;
        self.bucket
            .head(reference.object_key())
            .await
            .map_err(|_| dependency_unavailable())
    }

    fn descriptor_matches(
        stored: &Object,
        scope: &TenantScope,
        descriptor: &GenerationObjectDescriptor,
    ) -> Result<bool, GenerationPortError> {
        if stored.key() != descriptor.object_key() || stored.size() != descriptor.container_bytes()
        {
            return Ok(false);
        }
        let metadata = stored.custom_metadata().map_err(|_| integrity_failure())?;
        if metadata.get(META_TENANT_ID).map(String::as_str) != Some(scope.tenant_id().as_str())
            || metadata.get(META_PROFILE_ID).map(String::as_str)
                != Some(descriptor.profile_id().as_str())
            || metadata.get(META_GENERATION_ID).map(String::as_str)
                != Some(descriptor.generation_id().as_str())
            || metadata.get(META_METADATA_DIGEST).map(String::as_str)
                != Some(descriptor.metadata_digest())
            || metadata.get(META_CONTAINER_DIGEST).map(String::as_str)
                != Some(descriptor.container_digest())
        {
            return Ok(false);
        }
        let expected_checksum =
            decode_sha256_hex(descriptor.container_digest()).ok_or_else(integrity_failure)?;
        Ok(stored.checksum().sha256.as_deref() == Some(expected_checksum.as_slice()))
    }
}

impl GenerationObjectUploadPort for R2GenerationObjects {
    async fn put_generation_object_if_absent(
        &self,
        scope: &TenantScope,
        object: &ImmutableGenerationObject<'_>,
    ) -> Result<GenerationObjectUploadOutcome, GenerationPortError> {
        let descriptor = Self::validate_object(scope, object)?;
        let checksum = Sha256::digest(object.container()).to_vec();
        let created = self
            .bucket
            .put(object.object_key(), object.container().to_vec())
            .custom_metadata(Self::custom_metadata(scope, &descriptor))
            .sha256(checksum)
            .only_if(Conditional {
                etag_does_not_match: Some("*".to_owned()),
                ..Default::default()
            })
            .execute()
            .await
            .map_err(|_| dependency_unavailable())?;
        if created.is_some() {
            return Ok(GenerationObjectUploadOutcome::Created);
        }

        let Some(stored) = self.head_descriptor(scope, &descriptor).await? else {
            return Err(dependency_unavailable());
        };
        if Self::descriptor_matches(&stored, scope, &descriptor)? {
            Ok(GenerationObjectUploadOutcome::Idempotent)
        } else {
            Ok(GenerationObjectUploadOutcome::ImmutableConflict)
        }
    }
}

impl GenerationObjectExactVerifyPort for R2GenerationObjects {
    async fn verify_generation_object_exact(
        &self,
        scope: &TenantScope,
        object: &ImmutableGenerationObject<'_>,
    ) -> Result<bool, GenerationPortError> {
        let descriptor = Self::validate_object(scope, object)?;
        let Some(stored) = self.head_descriptor(scope, &descriptor).await? else {
            return Ok(false);
        };
        Self::descriptor_matches(&stored, scope, &descriptor)
    }
}

impl GenerationObjectDescriptorVerifyPort for R2GenerationObjects {
    async fn verify_generation_object_descriptor_exact(
        &self,
        scope: &TenantScope,
        descriptor: &GenerationObjectDescriptor,
    ) -> Result<bool, GenerationPortError> {
        let Some(stored) = self.head_descriptor(scope, descriptor).await? else {
            return Ok(false);
        };
        Self::descriptor_matches(&stored, scope, descriptor)
    }
}

impl GenerationObjectDescriptorReadPort for R2GenerationObjects {
    async fn load_generation_object_descriptor_exact(
        &self,
        scope: &TenantScope,
        reference: &GenerationObjectCatalogReference,
    ) -> Result<Option<GenerationObjectDescriptor>, GenerationPortError> {
        let Some(stored) = self.head_reference(scope, reference).await? else {
            return Ok(None);
        };
        if stored.size() == 0 {
            return Err(integrity_failure());
        }
        let descriptor = GenerationObjectDescriptor::new(
            reference.profile_id().clone(),
            reference.generation_id().clone(),
            reference.object_key(),
            reference.metadata_digest(),
            reference.container_digest(),
            stored.size(),
        );
        if Self::descriptor_matches(&stored, scope, &descriptor)? {
            Ok(Some(descriptor))
        } else {
            Err(integrity_failure())
        }
    }
}

fn canonical_object_key(scope: &TenantScope, profile_id: &str, generation_id: &str) -> String {
    format!(
        "tenants/{}/profiles/{profile_id}/generations/{generation_id}.bpgc",
        scope.tenant_id().as_str()
    )
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .as_bytes()
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
}

fn decode_sha256_hex(value: &str) -> Option<[u8; 32]> {
    if !is_sha256_hex(value) {
        return None;
    }
    let mut output = [0_u8; 32];
    for (index, chunk) in value.as_bytes().chunks_exact(2).enumerate() {
        let high = hex_nibble(chunk[0])?;
        let low = hex_nibble(chunk[1])?;
        output[index] = (high << 4) | low;
    }
    Some(output)
}

fn hex_nibble(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        _ => None,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn dependency_unavailable() -> GenerationPortError {
    GenerationPortError::new(GenerationPortErrorClass::DependencyUnavailable)
}

fn integrity_failure() -> GenerationPortError {
    GenerationPortError::new(GenerationPortErrorClass::IntegrityFailure)
}

#[cfg(test)]
mod tests {
    use super::{canonical_object_key, decode_sha256_hex, is_sha256_hex};
    use profile_platform_primitives::{TenantId, TenantScope};

    #[test]
    fn canonical_key_is_tenant_profile_and_generation_scoped()
    -> Result<(), Box<dyn std::error::Error>> {
        let scope = TenantScope::new(TenantId::parse("tenant_01JR2GEN")?);
        assert_eq!(
            canonical_object_key(&scope, "profile_01JR2GEN", "generation_01JR2GEN"),
            "tenants/tenant_01JR2GEN/profiles/profile_01JR2GEN/generations/generation_01JR2GEN.bpgc"
        );
        Ok(())
    }

    #[test]
    fn digest_shape_is_lowercase_sha256_only() {
        assert!(is_sha256_hex(&"a".repeat(64)));
        assert!(!is_sha256_hex(&"A".repeat(64)));
        assert!(!is_sha256_hex(&"a".repeat(63)));
        assert!(!is_sha256_hex(&"g".repeat(64)));
    }

    #[test]
    fn descriptor_checksum_hex_decodes_exactly() -> Result<(), &'static str> {
        let digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let decoded = decode_sha256_hex(digest).ok_or("valid digest")?;
        assert_eq!(decoded[0], 0x01);
        assert_eq!(decoded[1], 0x23);
        assert_eq!(decoded[31], 0xef);
        assert!(decode_sha256_hex(&"A".repeat(64)).is_none());
        Ok(())
    }
}
