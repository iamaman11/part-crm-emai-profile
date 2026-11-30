use crate::{CONTAINER_VERSION, EncryptedGenerationError};
use profile_platform_primitives::{GenerationId, ProfileId, TenantId};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use zeroize::Zeroizing;

const MAGIC: [u8; 8] = *b"BPGC0002";
const ALGORITHM_ID: u16 = 2;
const MAX_PLAINTEXT_BYTES: usize = 67_108_864;
/// Streaming-only bound is on BPGW0001 *encoded* plaintext, NOT merely
/// native user_data bytes. 512 MiB of Firefox files plus 100_000 paths of
/// up to 512 UTF-8 bytes requires ~562 MiB of encoded BPGW. The in-memory
/// convenience API keeps its historical 64 MiB cap; the streaming container
/// cap leaves room for a bounded canonical metadata prelude.
pub const MAX_STREAM_PLAINTEXT_BYTES: u64 = 603_979_776; // 576 MiB
pub const MAX_STREAM_CONTAINER_BYTES: u64 = 637_534_208; // 608 MiB
const MAX_CONTAINER_BYTES: usize = 83_886_080;
const MAX_METADATA_BYTES: usize = 4_096;
pub const MAX_GENERATION_METADATA_PRELUDE_BYTES: usize = MAGIC.len() + 4 + MAX_METADATA_BYTES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaintextDigest([u8; 32]);

impl PlaintextDigest {
    #[must_use]
    pub fn calculate(plaintext: &[u8]) -> Self {
        Self(Sha256::digest(plaintext).into())
    }

    #[must_use]
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MetadataDigest([u8; 32]);

impl MetadataDigest {
    #[must_use]
    fn calculate(metadata_bytes: &[u8]) -> Self {
        Self(Sha256::digest(metadata_bytes).into())
    }

    #[must_use]
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContainerDigest([u8; 32]);

impl ContainerDigest {
    #[must_use]
    pub fn calculate(container: &[u8]) -> Self {
        Self(Sha256::digest(container).into())
    }

    #[must_use]
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenerationIdentity {
    tenant_id: TenantId,
    profile_id: ProfileId,
    generation_id: GenerationId,
    base_generation_id: Option<GenerationId>,
}

impl GenerationIdentity {
    #[must_use]
    pub const fn new(
        tenant_id: TenantId,
        profile_id: ProfileId,
        generation_id: GenerationId,
        base_generation_id: Option<GenerationId>,
    ) -> Self {
        Self {
            tenant_id,
            profile_id,
            generation_id,
            base_generation_id,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenerationMetadata {
    tenant_id: TenantId,
    profile_id: ProfileId,
    generation_id: GenerationId,
    base_generation_id: Option<GenerationId>,
    plaintext_bytes: u64,
    plaintext_digest: PlaintextDigest,
}

impl GenerationMetadata {
    pub fn for_plaintext(
        identity: GenerationIdentity,
        plaintext: &[u8],
    ) -> Result<Self, EncryptedGenerationError> {
        if plaintext.len() > MAX_PLAINTEXT_BYTES {
            return Err(EncryptedGenerationError::PlaintextTooLarge);
        }
        let plaintext_bytes = u64::try_from(plaintext.len())
            .map_err(|_| EncryptedGenerationError::PlaintextTooLarge)?;
        let GenerationIdentity {
            tenant_id,
            profile_id,
            generation_id,
            base_generation_id,
        } = identity;
        Ok(Self {
            tenant_id,
            profile_id,
            generation_id,
            base_generation_id,
            plaintext_bytes,
            plaintext_digest: PlaintextDigest::calculate(plaintext),
        })
    }

    /// An inventory-verified first pass may already know the exact canonical
    /// BPGW digest/length before writer admission. Packaging MUST still re-read
    /// the native source and check this digest; this constructor alone never
    /// authenticates filesystem bytes or grants authority to publish.
    pub fn for_prehashed_stream(
        identity: GenerationIdentity,
        plaintext_bytes: u64,
        plaintext_digest: [u8; 32],
    ) -> Result<Self, EncryptedGenerationError> {
        if plaintext_bytes > MAX_STREAM_PLAINTEXT_BYTES {
            return Err(EncryptedGenerationError::PlaintextTooLarge);
        }
        let GenerationIdentity {
            tenant_id,
            profile_id,
            generation_id,
            base_generation_id,
        } = identity;
        Ok(Self {
            tenant_id,
            profile_id,
            generation_id,
            base_generation_id,
            plaintext_bytes,
            plaintext_digest: PlaintextDigest(plaintext_digest),
        })
    }

    /// Streaming first-pass SHA-256. The caller must use an immutable,
    /// checked source for both this pass and the subsequent seal operation.
    pub fn for_reader(
        identity: GenerationIdentity,
        source: &mut impl Read,
    ) -> Result<Self, StreamingGenerationError> {
        let mut digest = Sha256::new();
        let mut plaintext_bytes = 0_u64;
        let mut buffer = Zeroizing::new(vec![0_u8; 65_536]);
        loop {
            let count = source.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            plaintext_bytes = plaintext_bytes
                .checked_add(
                    u64::try_from(count)
                        .map_err(|_| EncryptedGenerationError::PlaintextTooLarge)?,
                )
                .ok_or(EncryptedGenerationError::PlaintextTooLarge)?;
            if plaintext_bytes > MAX_STREAM_PLAINTEXT_BYTES {
                return Err(EncryptedGenerationError::PlaintextTooLarge.into());
            }
            digest.update(&buffer[..count]);
        }
        let GenerationIdentity {
            tenant_id,
            profile_id,
            generation_id,
            base_generation_id,
        } = identity;
        Ok(Self {
            tenant_id,
            profile_id,
            generation_id,
            base_generation_id,
            plaintext_bytes,
            plaintext_digest: PlaintextDigest(digest.finalize().into()),
        })
    }

    #[must_use]
    pub const fn tenant_id(&self) -> &TenantId {
        &self.tenant_id
    }

    #[must_use]
    pub const fn profile_id(&self) -> &ProfileId {
        &self.profile_id
    }

    #[must_use]
    pub const fn generation_id(&self) -> &GenerationId {
        &self.generation_id
    }

    #[must_use]
    pub const fn base_generation_id(&self) -> Option<&GenerationId> {
        self.base_generation_id.as_ref()
    }

    #[must_use]
    pub const fn plaintext_bytes(&self) -> u64 {
        self.plaintext_bytes
    }

    #[must_use]
    pub const fn plaintext_digest(&self) -> PlaintextDigest {
        self.plaintext_digest
    }

    #[must_use]
    pub fn object_key(&self) -> String {
        format!(
            "tenants/{}/profiles/{}/generations/{}.bpgc",
            self.tenant_id.as_str(),
            self.profile_id.as_str(),
            self.generation_id.as_str()
        )
    }

    pub fn canonical_digest(&self) -> Result<MetadataDigest, EncryptedGenerationError> {
        Ok(MetadataDigest::calculate(&self.encode()?))
    }

    fn validate_plaintext(&self, plaintext: &[u8]) -> Result<(), EncryptedGenerationError> {
        let bytes = u64::try_from(plaintext.len())
            .map_err(|_| EncryptedGenerationError::PlaintextTooLarge)?;
        if bytes != self.plaintext_bytes
            || PlaintextDigest::calculate(plaintext) != self.plaintext_digest
        {
            return Err(EncryptedGenerationError::MetadataMismatch);
        }
        Ok(())
    }

    fn encode(&self) -> Result<Vec<u8>, EncryptedGenerationError> {
        if self.plaintext_bytes > MAX_STREAM_PLAINTEXT_BYTES {
            return Err(EncryptedGenerationError::PlaintextTooLarge);
        }
        let mut output = Vec::with_capacity(512);
        push_u16(&mut output, CONTAINER_VERSION);
        push_u16(&mut output, ALGORITHM_ID);
        push_string(&mut output, self.tenant_id.as_str())?;
        push_string(&mut output, self.profile_id.as_str())?;
        push_string(&mut output, self.generation_id.as_str())?;
        match &self.base_generation_id {
            Some(generation_id) => {
                output.push(1);
                push_string(&mut output, generation_id.as_str())?;
            }
            None => output.push(0),
        }
        push_u64(&mut output, self.plaintext_bytes);
        output.extend_from_slice(&self.plaintext_digest.bytes());
        if output.len() > MAX_METADATA_BYTES {
            return Err(EncryptedGenerationError::InvalidContainer);
        }
        Ok(output)
    }

    fn decode(bytes: &[u8]) -> Result<Self, EncryptedGenerationError> {
        let mut cursor = Cursor::new(bytes);
        if cursor.read_u16()? != CONTAINER_VERSION || cursor.read_u16()? != ALGORITHM_ID {
            return Err(EncryptedGenerationError::UnsupportedVersion);
        }
        let tenant_id = TenantId::parse(cursor.read_string()?)
            .map_err(|_| EncryptedGenerationError::InvalidContainer)?;
        let profile_id = ProfileId::parse(cursor.read_string()?)
            .map_err(|_| EncryptedGenerationError::InvalidContainer)?;
        let generation_id = GenerationId::parse(cursor.read_string()?)
            .map_err(|_| EncryptedGenerationError::InvalidContainer)?;
        let base_generation_id = match cursor.read_u8()? {
            0 => None,
            1 => Some(
                GenerationId::parse(cursor.read_string()?)
                    .map_err(|_| EncryptedGenerationError::InvalidContainer)?,
            ),
            _ => return Err(EncryptedGenerationError::InvalidContainer),
        };
        let plaintext_bytes = cursor.read_u64()?;
        if plaintext_bytes > MAX_STREAM_PLAINTEXT_BYTES {
            return Err(EncryptedGenerationError::PlaintextTooLarge);
        }
        let plaintext_digest = {
            let mut digest = [0_u8; 32];
            digest.copy_from_slice(cursor.take(32)?);
            PlaintextDigest(digest)
        };
        if !cursor.is_finished() {
            return Err(EncryptedGenerationError::InvalidContainer);
        }
        Ok(Self {
            tenant_id,
            profile_id,
            generation_id,
            base_generation_id,
            plaintext_bytes,
            plaintext_digest,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InspectedGenerationMetadataPrelude {
    metadata: GenerationMetadata,
    metadata_digest: MetadataDigest,
    prelude_bytes: usize,
}

impl InspectedGenerationMetadataPrelude {
    #[must_use]
    pub const fn metadata(&self) -> &GenerationMetadata {
        &self.metadata
    }

    #[must_use]
    pub const fn metadata_digest(&self) -> MetadataDigest {
        self.metadata_digest
    }

    #[must_use]
    pub const fn prelude_bytes(&self) -> usize {
        self.prelude_bytes
    }
}

pub fn inspect_generation_metadata_prelude(
    container_or_prelude: &[u8],
) -> Result<InspectedGenerationMetadataPrelude, EncryptedGenerationError> {
    if container_or_prelude.len() > MAX_CONTAINER_BYTES {
        return Err(EncryptedGenerationError::InvalidContainer);
    }
    let mut cursor = Cursor::new(container_or_prelude);
    if cursor.take(MAGIC.len())? != MAGIC {
        return Err(EncryptedGenerationError::InvalidContainer);
    }
    let metadata_length = usize::try_from(cursor.read_u32()?)
        .map_err(|_| EncryptedGenerationError::InvalidContainer)?;
    if metadata_length == 0 || metadata_length > MAX_METADATA_BYTES {
        return Err(EncryptedGenerationError::InvalidContainer);
    }
    let metadata_bytes = cursor.take(metadata_length)?;
    let metadata = GenerationMetadata::decode(metadata_bytes)?;
    Ok(InspectedGenerationMetadataPrelude {
        metadata,
        metadata_digest: MetadataDigest::calculate(metadata_bytes),
        prelude_bytes: cursor.position,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SealedGeneration {
    metadata: GenerationMetadata,
    metadata_digest: MetadataDigest,
    container: Vec<u8>,
    container_digest: ContainerDigest,
}

impl SealedGeneration {
    #[must_use]
    pub const fn metadata(&self) -> &GenerationMetadata {
        &self.metadata
    }

    #[must_use]
    pub const fn metadata_digest(&self) -> MetadataDigest {
        self.metadata_digest
    }

    #[must_use]
    pub fn container(&self) -> &[u8] {
        &self.container
    }

    #[must_use]
    pub const fn container_digest(&self) -> ContainerDigest {
        self.container_digest
    }

    #[must_use]
    pub fn into_container(self) -> Vec<u8> {
        self.container
    }
}

pub struct OpenedGeneration {
    metadata: GenerationMetadata,
    plaintext: Zeroizing<Vec<u8>>,
}

impl OpenedGeneration {
    #[must_use]
    pub const fn metadata(&self) -> &GenerationMetadata {
        &self.metadata
    }

    #[must_use]
    pub fn plaintext(&self) -> &[u8] {
        &self.plaintext
    }

    pub(crate) fn into_parts(self) -> (GenerationMetadata, Zeroizing<Vec<u8>>) {
        (self.metadata, self.plaintext)
    }
}

pub fn seal_generation(
    metadata: &GenerationMetadata,
    plaintext: &[u8],
) -> Result<SealedGeneration, EncryptedGenerationError> {
    metadata.validate_plaintext(plaintext)?;
    let mut container = Vec::with_capacity(plaintext.len().saturating_add(512));
    let report = seal_generation_streaming(metadata, &mut plaintext.as_ref(), &mut container)
        .map_err(|error| match error {
            StreamingGenerationError::Crypto(reason) => reason,
            StreamingGenerationError::Io(_) => EncryptedGenerationError::InvalidContainer,
        })?;
    if container.len() > MAX_CONTAINER_BYTES {
        return Err(EncryptedGenerationError::PlaintextTooLarge);
    }
    Ok(SealedGeneration {
        metadata: metadata.clone(),
        metadata_digest: report.metadata_digest(),
        container,
        container_digest: report.container_digest(),
    })
}

pub fn open_generation(
    container: &[u8],
) -> Result<OpenedGeneration, EncryptedGenerationError> {
    let inspected = inspect_generation_metadata_prelude(container)?;
    // Legacy Vec-returning entrypoint must NOT allocate 512 MiB just because
    // streamed metadata decode can now parse that amount.
    if inspected.metadata().plaintext_bytes() > MAX_PLAINTEXT_BYTES as u64 {
        return Err(EncryptedGenerationError::PlaintextTooLarge);
    }
    let mut plaintext = Zeroizing::new(Vec::new());
    let report = open_generation_streaming(&mut container.as_ref(), &mut *plaintext)
        .map_err(|error| match error {
            StreamingGenerationError::Crypto(reason) => reason,
            StreamingGenerationError::Io(_) => EncryptedGenerationError::InvalidContainer,
        })?;
    Ok(OpenedGeneration {
        metadata: report.metadata().clone(),
        plaintext,
    })
}

pub fn open_generation_expected(
    container: &[u8],
    tenant_id: &TenantId,
    profile_id: &ProfileId,
    generation_id: &GenerationId,
) -> Result<OpenedGeneration, EncryptedGenerationError> {
    let opened = open_generation(container)?;
    if opened.metadata().tenant_id() != tenant_id
        || opened.metadata().profile_id() != profile_id
        || opened.metadata().generation_id() != generation_id
    {
        return Err(EncryptedGenerationError::IdentityMismatch);
    }
    Ok(opened)
}

/// Typed I/O boundary: a failed source/sink must never be disguised as a
/// successfully verified generation. Caller owns fsynced staging and
/// MUST publish only after Ok(...) and inventory validation.
#[derive(Debug)]
pub enum StreamingGenerationError {
    Io(std::io::Error),
    Crypto(EncryptedGenerationError),
}

impl std::fmt::Display for StreamingGenerationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "encrypted-generation stream I/O: {error}"),
            Self::Crypto(error) => write!(f, "encrypted-generation stream rejected: {error}"),
        }
    }
}
impl std::error::Error for StreamingGenerationError {}
impl From<std::io::Error> for StreamingGenerationError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<EncryptedGenerationError> for StreamingGenerationError {
    fn from(error: EncryptedGenerationError) -> Self {
        Self::Crypto(error)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreamingGenerationReport {
    metadata: GenerationMetadata,
    metadata_digest: MetadataDigest,
    container_digest: ContainerDigest,
    container_bytes: u64,
}

impl StreamingGenerationReport {
    #[must_use]
    pub const fn metadata(&self) -> &GenerationMetadata {
        &self.metadata
    }
    #[must_use]
    pub const fn metadata_digest(&self) -> MetadataDigest {
        self.metadata_digest
    }
    #[must_use]
    pub const fn container_digest(&self) -> ContainerDigest {
        self.container_digest
    }
    #[must_use]
    pub const fn container_bytes(&self) -> u64 {
        self.container_bytes
    }
}

/// BPGC0002: a versioned SHA-256-verified plaintext object. R2 owns
/// encryption at rest and TLS protects transfer. No application AEAD exists.
/// The sink is UNTRUSTED until the complete source/digest has been checked.
pub fn seal_generation_streaming(
    metadata: &GenerationMetadata,
    source: &mut impl Read,
    sink: &mut impl Write,
) -> Result<StreamingGenerationReport, StreamingGenerationError> {
    if metadata.plaintext_bytes() > MAX_STREAM_PLAINTEXT_BYTES {
        return Err(EncryptedGenerationError::PlaintextTooLarge.into());
    }
    let metadata_bytes = metadata.encode()?;
    let metadata_digest = MetadataDigest::calculate(&metadata_bytes);
    let mut bytes = 0_u64;
    let mut hashed = Sha256::new();
    stream_write(sink, &mut hashed, &mut bytes, &MAGIC)?;
    stream_write(
        sink,
        &mut hashed,
        &mut bytes,
        &u32::try_from(metadata_bytes.len())
            .map_err(|_| EncryptedGenerationError::InvalidContainer)?
            .to_be_bytes(),
    )?;
    stream_write(sink, &mut hashed, &mut bytes, &metadata_bytes)?;
    let mut buffer = Zeroizing::new(vec![0_u8; 65_536]);
    let mut original_hash = Sha256::new();
    let mut remaining = metadata.plaintext_bytes();
    while remaining != 0 {
        let count = usize::try_from(remaining.min(buffer.len() as u64))
            .map_err(|_| EncryptedGenerationError::PlaintextTooLarge)?;
        source.read_exact(&mut buffer[..count])?;
        original_hash.update(&buffer[..count]);
        stream_write(sink, &mut hashed, &mut bytes, &buffer[..count])?;
        remaining -= count as u64;
    }
    // Refuse changed source and appended bytes before reporting publishable bytes.
    let mut trailing = [0_u8; 1];
    if source.read(&mut trailing)? != 0
        || PlaintextDigest(original_hash.finalize().into()) != metadata.plaintext_digest()
    {
        return Err(EncryptedGenerationError::MetadataMismatch.into());
    }
    Ok(StreamingGenerationReport {
        metadata: metadata.clone(),
        metadata_digest,
        container_digest: ContainerDigest(hashed.finalize().into()),
        container_bytes: bytes,
    })
}

/// Copy an R2 generation into an unpublished sink while checking exact
/// identity metadata, total byte length, SHA-256 and strict EOF.
/// Caller MUST separately match the full-container digest against the exact
/// authorized D1/R2 descriptor before publishing any native browser files.
pub fn open_generation_streaming(
    source: &mut impl Read,
    sink: &mut impl Write,
) -> Result<StreamingGenerationReport, StreamingGenerationError> {
    let mut bytes = 0_u64;
    let mut hashed = Sha256::new();
    let mut prefix = [0_u8; 12];
    stream_read(source, &mut hashed, &mut bytes, &mut prefix)?;
    if prefix[..8] != MAGIC {
        return Err(EncryptedGenerationError::InvalidContainer.into());
    }
    let meta_len = u32::from_be_bytes(
        prefix[8..12]
            .try_into()
            .map_err(|_| EncryptedGenerationError::InvalidContainer)?,
    ) as usize;
    if meta_len == 0 || meta_len > MAX_METADATA_BYTES {
        return Err(EncryptedGenerationError::InvalidContainer.into());
    }
    let mut meta = vec![0_u8; meta_len];
    stream_read(source, &mut hashed, &mut bytes, &mut meta)?;
    let metadata = GenerationMetadata::decode(&meta)?;
    let metadata_digest = MetadataDigest::calculate(&meta);
    let mut plain_hash = Sha256::new();
    let mut remaining = metadata.plaintext_bytes();
    let mut buffer = Zeroizing::new(vec![0_u8; 65_536]);
    while remaining != 0 {
        let count = usize::try_from(remaining.min(buffer.len() as u64))
            .map_err(|_| EncryptedGenerationError::PlaintextTooLarge)?;
        stream_read(source, &mut hashed, &mut bytes, &mut buffer[..count])?;
        plain_hash.update(&buffer[..count]);
        sink.write_all(&buffer[..count])?;
        remaining -= count as u64;
    }
    if PlaintextDigest(plain_hash.finalize().into()) != metadata.plaintext_digest() {
        return Err(EncryptedGenerationError::DigestMismatch.into());
    }
    let mut trailing = [0_u8; 1];
    if source.read(&mut trailing)? != 0 {
        return Err(EncryptedGenerationError::InvalidContainer.into());
    }
    Ok(StreamingGenerationReport {
        metadata,
        metadata_digest,
        container_digest: ContainerDigest(hashed.finalize().into()),
        container_bytes: bytes,
    })
}

fn stream_write(
    sink: &mut impl Write,
    hasher: &mut Sha256,
    bytes: &mut u64,
    data: &[u8],
) -> Result<(), StreamingGenerationError> {
    let next = bytes
        .checked_add(data.len() as u64)
        .ok_or(EncryptedGenerationError::PlaintextTooLarge)?;
    if next > MAX_STREAM_CONTAINER_BYTES {
        return Err(EncryptedGenerationError::PlaintextTooLarge.into());
    }
    sink.write_all(data)?;
    hasher.update(data);
    *bytes = next;
    Ok(())
}

fn stream_read(
    source: &mut impl Read,
    hasher: &mut Sha256,
    bytes: &mut u64,
    data: &mut [u8],
) -> Result<(), StreamingGenerationError> {
    let next = bytes
        .checked_add(data.len() as u64)
        .ok_or(EncryptedGenerationError::PlaintextTooLarge)?;
    if next > MAX_STREAM_CONTAINER_BYTES {
        return Err(EncryptedGenerationError::PlaintextTooLarge.into());
    }
    source.read_exact(data)?;
    hasher.update(data);
    *bytes = next;
    Ok(())
}

fn push_string(output: &mut Vec<u8>, value: &str) -> Result<(), EncryptedGenerationError> {
    let length =
        u16::try_from(value.len()).map_err(|_| EncryptedGenerationError::InvalidContainer)?;
    push_u16(output, length);
    output.extend_from_slice(value.as_bytes());
    Ok(())
}

fn push_u16(output: &mut Vec<u8>, value: u16) {
    output.extend_from_slice(&value.to_be_bytes());
}

fn push_u32(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_be_bytes());
}

fn push_u64(output: &mut Vec<u8>, value: u64) {
    output.extend_from_slice(&value.to_be_bytes());
}

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], EncryptedGenerationError> {
        let end = self
            .position
            .checked_add(length)
            .ok_or(EncryptedGenerationError::InvalidContainer)?;
        let value = self
            .bytes
            .get(self.position..end)
            .ok_or(EncryptedGenerationError::InvalidContainer)?;
        self.position = end;
        Ok(value)
    }

    fn read_u8(&mut self) -> Result<u8, EncryptedGenerationError> {
        self.take(1)?
            .first()
            .copied()
            .ok_or(EncryptedGenerationError::InvalidContainer)
    }

    fn read_u16(&mut self) -> Result<u16, EncryptedGenerationError> {
        let mut bytes = [0_u8; 2];
        bytes.copy_from_slice(self.take(2)?);
        Ok(u16::from_be_bytes(bytes))
    }

    fn read_u32(&mut self) -> Result<u32, EncryptedGenerationError> {
        let mut bytes = [0_u8; 4];
        bytes.copy_from_slice(self.take(4)?);
        Ok(u32::from_be_bytes(bytes))
    }

    fn read_u64(&mut self) -> Result<u64, EncryptedGenerationError> {
        let mut bytes = [0_u8; 8];
        bytes.copy_from_slice(self.take(8)?);
        Ok(u64::from_be_bytes(bytes))
    }

    fn read_string(&mut self) -> Result<String, EncryptedGenerationError> {
        let length = usize::from(self.read_u16()?);
        let bytes = self.take(length)?;
        let value =
            core::str::from_utf8(bytes).map_err(|_| EncryptedGenerationError::InvalidContainer)?;
        Ok(value.to_owned())
    }

    const fn is_finished(&self) -> bool {
        self.position == self.bytes.len()
    }
}
