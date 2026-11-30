# Profile Generation Cloud Object Boundary

**Current format:** BPGC0002 (R2 provider encryption at rest + TLS + SHA-256).
This is the current normative generation format. No application AEAD,
generation DEK, nonce, keyring or decrypt operation is part of Save/Restore.
The earlier BPGC0001 implementation is historical and is intentionally
unsupported by the new reader. Its original design and test evidence remain
in repository history, not as a competing current contract.

## BPGC0002 change envelope (Issue #870, owner decision 2026-11-30)

- **Concern:** replace profile-generation application AEAD with existing
  native SHA-256-verified streaming packaging and provider protection.
- **Failed scenario / required capability:** observed legacy cold Restore
  spent 77.65 s in a combined generation opening/read/write phase;
  an end-to-end native Save speedup remains unmeasured.
- **Natural semantic owner:** existing generation container domain, Rust
  Bridge Save/Restore, Worker generation ingress and D1/R2 adapters.
- **Current duplicate/predecessor:** historical BPGC0001 application
  crypto container, root-keyring and issuance/derivation routes; deleted.
- **Target dependency direction:** typed domain and ports inward from
  Windows/Worker/D1/R2 adapters; one Sync and one Restore.
- **Changed public contracts:** versioned BPGC0002 bytes/metadata,
  full-object and decoded-snapshot SHA-256, exact length and strict EOF.
- **Breaking change:** YES; a BPGC0001 object cannot be read by this
  version. Unsupported formats fail closed.
- **Capability lifecycle/profile impact:** NONE to the selected product
  profile or capability set; the artifact/data-security contract changes.
- **Selected profile/effective-set disposition:** no promotion from code
  presence; existing STAGING and Production remain unmodified.
- **Data migration:** none implicit. Existing R2 and native browser data
  remain intact until a separately approved exact disposition.
- **Provider mutation:** NONE in this source transaction. Future effects
  need fresh provider observations, manifest and scoped authorization.
- **Files/mechanisms to delete:** old generation key derivation, keyring,
  encryption/decryption routes and their predecessor-only tests/config.
- **Explicit non-goals:** delete cookies, IndexedDB, extensions, user
  profiles or history; weaken ACL/CAS; add a second cleaner or daemon.
- **Positive acceptance:** exact-head required CI, native snapshot
  completeness and independently checked R2 object identity/digest.
- **Negative acceptance:** wrong identity, stale CURRENT/fence, changed
  bytes/digest/size, truncation, trailing data and legacy versions reject.
- **Rollback/recovery impact:** no automatic migration or rollback. The
  installed release, old R2 objects and local dirty files are preserved.

## Confidentiality And Integrity Boundary

R2 performs encryption at rest and TLS protects transfer. Worker ACL,
device admission, exact immutable object capabilities and D1 CAS govern
authorization and pointer mutation. The application does not encrypt the
generation payload before upload.

A full-object SHA-256 proves correspondence to the trusted authoritative
descriptor, not keyed authentication or secrecy. A holder of an effective
signed object-read capability can read profile contents. Therefore a
BPGC0002 object is still credential-equivalent, must remain private,
and must never be logged, included in ordinary evidence or exposed via
public bucket access. Provider encryption at rest is not end-to-end
encryption.

## Normative BPGC0002 Object

```text
magic                 8 bytes = "BPGC0002"
metadata_length       u32 big-endian, 1..4096
metadata              canonical versioned identity metadata
payload               exact raw BPGW browser snapshot
EOF                   no trailing bytes
```

Canonical metadata carries `container_version=2` and `algorithm_id=2`
as u16 values, typed length-prefixed tenant/profile/generation IDs,
optional base-generation ID, snapshot byte count (u64), and snapshot
SHA-256 (32 bytes). There is no generation key ID, DEK, nonce, ciphertext,
per-chunk authentication tag or parallel version decoder.

Save validates the original native snapshot's exact digest and byte
length before reporting publishable bytes. The existing Worker must
authorize one writer/fence and exact successor; the R2 object remains
immutable; D1 descriptor verification and CAS select CURRENT.

Restore downloads only the server-selected immutable CURRENT object to
unpublished staging, checks the full-object SHA-256 and exact length
against its authoritative descriptor, validates canonical metadata and
identity, streams the BPGW snapshot through its own integrity and
inventory checks, then publishes native files only after complete
verification under the existing local writer lock. Unknown or legacy
containers fail closed without replacing existing browser state.

## Historical BPGC0001 Disposition

The earlier AEAD format is not converted in place or interpreted as
BPGC0002. A current STAGING object of that format requires a separately
authorized migration or retirement strategy before deployment of this
reader. Git history preserves the old Step 9 specification for
forensic provenance only; it is not executable current policy.

The existing `Encrypted Generation Linux And WASM` and `Encrypted
Generation Windows` CI job names are stable governance contexts, not a
claim that BPGC0002 still uses application encryption.
