use application_ports::generation_objects::GenerationObjectDescriptor;
use cloudflare_adapters::r2_generation_upload_capability::{
    R2GenerationUploadCapabilityError, R2GenerationUploadCapabilitySigner,
    R2GenerationUploadSigningTime, R2SigV4Credentials,
};
use profile_platform_primitives::{GenerationId, ProfileId, TenantId, TenantScope};

fn descriptor() -> Result<GenerationObjectDescriptor, Box<dyn std::error::Error>> {
    Ok(GenerationObjectDescriptor::new(
        ProfileId::parse("profile_upload_capability_01")?,
        GenerationId::parse("generation_upload_capability_01")?,
        "tenants/tenant_upload_capability_01/profiles/profile_upload_capability_01/generations/generation_upload_capability_01.bpgc",
        "d".repeat(64),
        "e".repeat(64),
        4096,
    ))
}

fn signer() -> Result<R2GenerationUploadCapabilitySigner, Box<dyn std::error::Error>> {
    Ok(R2GenerationUploadCapabilitySigner::new(
        "0123456789abcdef0123456789abcdef",
        "profile-generations",
        R2SigV4Credentials::new("ACCESSKEYEXAMPLE", "secret-example-key")?,
    )?)
}

#[test]
fn signed_upload_enforces_expiry_bounds() -> Result<(), Box<dyn std::error::Error>> {
    let signer = signer()?;
    let scope = TenantScope::new(TenantId::parse("tenant_upload_capability_01")?);
    let at = R2GenerationUploadSigningTime::parse("20260810T120000Z")?;
    let descriptor = descriptor()?;
    for seconds in [1, 300] {
        let capability = signer.sign_put(&scope, &descriptor, &at, seconds)?;
        assert_eq!(capability.expires_seconds(), seconds);
        assert!(
            capability
                .url()
                .contains(&format!("X-Amz-Expires={seconds}&"))
        );
        assert!(
            capability
                .headers()
                .iter()
                .any(|(name, value)| name == "if-none-match" && value == "*")
        );
    }
    for seconds in [0, 301, u32::MAX] {
        assert_eq!(
            signer.sign_put(&scope, &descriptor, &at, seconds).err(),
            Some(R2GenerationUploadCapabilityError::InvalidExpiry)
        );
    }
    Ok(())
}
