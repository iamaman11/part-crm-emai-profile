use super::{
    CloudGenerationRepository, CloudGenerationStatus, ContainerDigest, EncryptedGenerationError,
    GenerationIdentity, GenerationMetadata, MAX_GENERATION_METADATA_PRELUDE_BYTES,
    MAX_STREAM_PLAINTEXT_BYTES, PublishResult, inspect_generation_metadata_prelude,
    open_generation, open_generation_expected, open_generation_streaming, seal_generation,
    seal_generation_streaming,
};
use profile_platform_primitives::{GenerationId, ProfileId, TenantId, UnixMillis};
use std::io::{Cursor, Read};

fn ids() -> Result<(TenantId, ProfileId, GenerationId), Box<dyn std::error::Error>> {
    Ok((
        TenantId::parse("tenant_01JSTEP9")?,
        ProfileId::parse("profile_01JSTEP9")?,
        GenerationId::parse("generation_01JSTEP9")?,
    ))
}

fn metadata(plaintext: &[u8]) -> Result<GenerationMetadata, Box<dyn std::error::Error>> {
    let (tenant, profile, generation) = ids()?;
    Ok(GenerationMetadata::for_plaintext(
        GenerationIdentity::new(tenant, profile, generation, None),
        plaintext,
    )?)
}

#[test]
fn native_r2_sha256_generation_round_trip_and_stream_bytes_match()
-> Result<(), Box<dyn std::error::Error>> {
    let source = vec![0x5a; 97_001];
    let meta = metadata(&source)?;
    let sealed = seal_generation(&meta, &source)?;
    assert_eq!(&sealed.container()[..8], b"BPGC0002");
    assert_eq!(open_generation(sealed.container())?.plaintext(), source);
    let mut streamed = Vec::new();
    let report = seal_generation_streaming(&meta, &mut source.as_slice(), &mut streamed)?;
    assert_eq!(sealed.container(), streamed);
    assert_eq!(sealed.metadata_digest(), report.metadata_digest());
    assert_eq!(sealed.container_digest(), report.container_digest());
    assert_eq!(sealed.container().len() as u64, report.container_bytes());
    let mut opened = Vec::new();
    let checked = open_generation_streaming(&mut streamed.as_slice(), &mut opened)?;
    assert_eq!(opened, source);
    assert_eq!(checked.container_digest(), report.container_digest());
    assert_eq!(
        ContainerDigest::calculate(&streamed),
        report.container_digest()
    );
    Ok(())
}

#[test]
fn exact_metadata_prelude_is_canonical_and_bounded() -> Result<(), Box<dyn std::error::Error>> {
    let sealed = seal_generation(&metadata(b"hello")?, b"hello")?;
    let inspected = inspect_generation_metadata_prelude(sealed.container())?;
    assert_eq!(inspected.metadata(), sealed.metadata());
    assert_eq!(inspected.metadata_digest(), sealed.metadata_digest());
    let prelude = &sealed.container()[..inspected.prelude_bytes()];
    assert!(prelude.len() <= MAX_GENERATION_METADATA_PRELUDE_BYTES);
    assert_eq!(inspect_generation_metadata_prelude(prelude)?, inspected);
    let mut changed = prelude.to_vec();
    changed[0] ^= 1;
    assert!(inspect_generation_metadata_prelude(&changed).is_err());
    Ok(())
}

#[test]
fn changed_payload_length_trailing_bytes_and_legacy_aead_fail_closed()
-> Result<(), Box<dyn std::error::Error>> {
    let sealed = seal_generation(&metadata(b"real Firefox payload")?, b"real Firefox payload")?;
    let bytes = sealed.container();
    let mut changed = bytes.to_vec();
    *changed.last_mut().ok_or("missing payload byte")? ^= 1;
    assert!(matches!(
        open_generation(&changed),
        Err(EncryptedGenerationError::DigestMismatch)
    ));
    assert!(open_generation(&bytes[..bytes.len() - 1]).is_err());
    let mut trailing = bytes.to_vec();
    trailing.push(0);
    assert!(matches!(
        open_generation(&trailing),
        Err(EncryptedGenerationError::InvalidContainer)
    ));
    let mut old = bytes.to_vec();
    old[..8].copy_from_slice(b"BPGC0001");
    assert!(open_generation(&old).is_err());
    let (tenant, profile, _) = ids()?;
    let other = GenerationId::parse("generation_01JOTHER")?;
    assert!(matches!(
        open_generation_expected(bytes, &tenant, &profile, &other),
        Err(EncryptedGenerationError::IdentityMismatch)
    ));
    Ok(())
}

#[test]
fn prehashed_stream_rejects_changed_source_and_extra_bytes()
-> Result<(), Box<dyn std::error::Error>> {
    let source = b"source".to_vec();
    let meta = metadata(&source)?;
    let mut extra = source.clone();
    extra.push(0);
    assert!(seal_generation_streaming(&meta, &mut extra.as_slice(), &mut Vec::new()).is_err());
    let mut changed = source.clone();
    changed[0] ^= 1;
    assert!(seal_generation_streaming(&meta, &mut changed.as_slice(), &mut Vec::new()).is_err());
    assert!(seal_generation_streaming(&meta, &mut (&source[..2]), &mut Vec::new()).is_err());
    Ok(())
}

#[test]
fn sink_is_not_authoritative_until_digest_and_eof_check_pass()
-> Result<(), Box<dyn std::error::Error>> {
    let meta = metadata(b"unchanged")?;
    let mut corrupt = seal_generation(&meta, b"unchanged")?.into_container();
    corrupt.push(0);
    let mut unpublished = Vec::new();
    assert!(open_generation_streaming(&mut corrupt.as_slice(), &mut unpublished).is_err());
    assert_eq!(unpublished, b"unchanged");
    Ok(())
}

#[test]
fn bounded_stream_rejects_oversized_encoded_snapshot() -> Result<(), Box<dyn std::error::Error>> {
    let (tenant, profile, generation) = ids()?;
    let result = GenerationMetadata::for_prehashed_stream(
        GenerationIdentity::new(tenant, profile, generation, None),
        MAX_STREAM_PLAINTEXT_BYTES + 1,
        [0; 32],
    );
    assert!(matches!(
        result,
        Err(EncryptedGenerationError::PlaintextTooLarge)
    ));
    Ok(())
}

#[test]
fn fake_catalog_retains_exact_immutable_bytes_and_cas_current()
-> Result<(), Box<dyn std::error::Error>> {
    let meta = metadata(b"first")?;
    let mut repo = CloudGenerationRepository::default();
    assert_eq!(
        repo.publish(meta.clone(), b"first", UnixMillis::new(1))?,
        PublishResult::Created
    );
    assert_eq!(
        repo.publish(meta.clone(), b"first", UnixMillis::new(1))?,
        PublishResult::Idempotent
    );
    assert!(
        repo.publish(meta.clone(), b"other", UnixMillis::new(2))
            .is_err()
    );
    let current = repo.commit_current(0, meta.generation_id())?;
    assert_eq!(current.version(), 1);
    assert!(matches!(
        repo.commit_current(0, meta.generation_id()),
        Err(EncryptedGenerationError::StalePointer)
    ));
    assert_eq!(
        repo.restore(meta.generation_id(), UnixMillis::new(2))?
            .plaintext(),
        b"first"
    );
    Ok(())
}

#[test]
fn modified_immutable_r2_object_is_quarantined_before_restore()
-> Result<(), Box<dyn std::error::Error>> {
    let meta = metadata(b"untampered")?;
    let mut repo = CloudGenerationRepository::default();
    repo.publish(meta.clone(), b"untampered", UnixMillis::new(1))?;
    repo.commit_current(0, meta.generation_id())?;
    repo.corrupt_object_for_test(meta.generation_id(), 0)?;
    assert!(matches!(
        repo.restore(meta.generation_id(), UnixMillis::new(2)),
        Err(EncryptedGenerationError::DigestMismatch)
    ));
    assert_eq!(
        repo.record(meta.generation_id())
            .ok_or("missing record")?
            .status(),
        CloudGenerationStatus::Quarantined
    );
    Ok(())
}

#[test]
fn read_failure_is_not_a_successful_generation() -> Result<(), Box<dyn std::error::Error>> {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("broken source"))
        }
    }
    let mut out = Cursor::new(Vec::new());
    assert!(seal_generation_streaming(&metadata(b"hello")?, &mut Broken, &mut out).is_err());
    Ok(())
}
