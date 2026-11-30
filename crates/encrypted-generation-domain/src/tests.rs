use super::{
    CloudGenerationRepository, ContainerDigest, EncryptedGenerationError, GenerationIdentity,
    GenerationMetadata, MAX_GENERATION_METADATA_PRELUDE_BYTES, MAX_STREAM_PLAINTEXT_BYTES,
    PublishResult, inspect_generation_metadata_prelude, open_generation,
    open_generation_expected, open_generation_streaming, seal_generation,
    seal_generation_streaming,
};
use profile_platform_primitives::{GenerationId, ProfileId, TenantId, UnixMillis};
use std::io::{Cursor, Read};

fn ids() -> (TenantId, ProfileId, GenerationId) {
    (
        TenantId::parse("tenant_01JSTEP9").unwrap(),
        ProfileId::parse("profile_01JSTEP9").unwrap(),
        GenerationId::parse("generation_01JSTEP9").unwrap(),
    )
}

fn metadata(plaintext: &[u8]) -> GenerationMetadata {
    let (tenant, profile, generation) = ids();
    GenerationMetadata::for_plaintext(
        GenerationIdentity::new(tenant, profile, generation, None),
        plaintext,
    )
    .unwrap()
}

#[test]
fn native_r2_sha256_generation_round_trip_and_stream_bytes_match() {
    let source = vec![0x5a; 97_001];
    let meta = metadata(&source);
    let sealed = seal_generation(&meta, &source).unwrap();
    assert_eq!(&sealed.container()[..8], b"BPGC0002");
    assert_eq!(open_generation(sealed.container()).unwrap().plaintext(), source);
    let mut streamed = Vec::new();
    let report = seal_generation_streaming(&meta, &mut source.as_slice(), &mut streamed).unwrap();
    assert_eq!(sealed.container(), streamed);
    assert_eq!(sealed.metadata_digest(), report.metadata_digest());
    assert_eq!(sealed.container_digest(), report.container_digest());
    assert_eq!(sealed.container().len() as u64, report.container_bytes());
    let mut opened = Vec::new();
    let checked = open_generation_streaming(&mut streamed.as_slice(), &mut opened).unwrap();
    assert_eq!(opened, source);
    assert_eq!(checked.container_digest(), report.container_digest());
    assert_eq!(ContainerDigest::calculate(&streamed), report.container_digest());
}

#[test]
fn exact_metadata_prelude_is_canonical_and_bounded() {
    let sealed = seal_generation(&metadata(b"hello"), b"hello").unwrap();
    let inspected = inspect_generation_metadata_prelude(sealed.container()).unwrap();
    assert_eq!(inspected.metadata(), sealed.metadata());
    assert_eq!(inspected.metadata_digest(), sealed.metadata_digest());
    let prelude = &sealed.container()[..inspected.prelude_bytes()];
    assert!(prelude.len() <= MAX_GENERATION_METADATA_PRELUDE_BYTES);
    assert_eq!(inspect_generation_metadata_prelude(prelude).unwrap(), inspected);
    let mut changed = prelude.to_vec();
    changed[0] ^= 1;
    assert!(inspect_generation_metadata_prelude(&changed).is_err());
}

#[test]
fn changed_payload_length_trailing_bytes_and_legacy_aead_fail_closed() {
    let sealed = seal_generation(&metadata(b"real Firefox payload"), b"real Firefox payload")
        .unwrap();
    let bytes = sealed.container();
    let mut changed = bytes.to_vec();
    *changed.last_mut().unwrap() ^= 1;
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
    let (tenant, profile, _) = ids();
    let other = GenerationId::parse("generation_01JOTHER").unwrap();
    assert!(matches!(
        open_generation_expected(bytes, &tenant, &profile, &other),
        Err(EncryptedGenerationError::IdentityMismatch)
    ));
}

#[test]
fn prehashed_stream_rejects_changed_source_and_extra_bytes() {
    let source = b"source".to_vec();
    let meta = metadata(&source);
    let mut extra = source.clone();
    extra.push(0);
    assert!(seal_generation_streaming(&meta, &mut extra.as_slice(), &mut Vec::new()).is_err());
    let mut changed = source.clone();
    changed[0] ^= 1;
    assert!(seal_generation_streaming(&meta, &mut changed.as_slice(), &mut Vec::new()).is_err());
    assert!(seal_generation_streaming(&meta, &mut (&source[..2]), &mut Vec::new()).is_err());
}

#[test]
fn sink_is_not_authoritative_until_digest_and_eof_check_pass() {
    let meta = metadata(b"unchanged");
    let mut corrupt = seal_generation(&meta, b"unchanged").unwrap().into_container();
    corrupt.push(0);
    let mut unpublished = Vec::new();
    assert!(open_generation_streaming(&mut corrupt.as_slice(), &mut unpublished).is_err());
    assert_eq!(unpublished, b"unchanged");
}

#[test]
fn bounded_stream_rejects_oversized_encoded_snapshot() {
    let (tenant, profile, generation) = ids();
    let result = GenerationMetadata::for_prehashed_stream(
        GenerationIdentity::new(tenant, profile, generation, None),
        MAX_STREAM_PLAINTEXT_BYTES + 1,
        [0; 32],
    );
    assert!(matches!(result, Err(EncryptedGenerationError::PlaintextTooLarge)));
}

#[test]
fn fake_catalog_retains_exact_immutable_bytes_and_cas_current() {
    let meta = metadata(b"first");
    let mut repo = CloudGenerationRepository::default();
    assert_eq!(
        repo.publish(meta.clone(), b"first", UnixMillis::new(1)).unwrap(),
        PublishResult::Created
    );
    assert_eq!(
        repo.publish(meta.clone(), b"first", UnixMillis::new(1)).unwrap(),
        PublishResult::Idempotent
    );
    assert!(repo.publish(meta.clone(), b"other", UnixMillis::new(2)).is_err());
    let current = repo.commit_current(0, meta.generation_id()).unwrap();
    assert_eq!(current.version(), 1);
    assert!(matches!(
        repo.commit_current(0, meta.generation_id()),
        Err(EncryptedGenerationError::StalePointer)
    ));
    assert_eq!(
        repo.restore(meta.generation_id(), UnixMillis::new(2))
            .unwrap()
            .plaintext(),
        b"first"
    );
}

#[test]
fn read_failure_is_not_a_successful_generation() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("broken source"))
        }
    }
    let mut out = Cursor::new(Vec::new());
    assert!(seal_generation_streaming(&metadata(b"hello"), &mut Broken, &mut out).is_err());
}
