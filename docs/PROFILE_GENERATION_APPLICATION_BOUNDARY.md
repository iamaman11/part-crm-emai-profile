# Profile Generation Application Boundary

**Status:** Phase 0F accepted architecture for generation register / visible-by-ID / verify / activate / deactivate / quarantine.

**Scope:** architecture convergence only. This slice preserves the accepted generation state machine and observable HTTP contract. It does not add lifecycle states, redesign object storage, expand coordinator/Bridge protocols, or promote production readiness.

## Accepted Ownership

```text
HTTP / Workers SDK
  -> apps/control-plane-worker/src/profile_generations.rs
     thin transport: actor/path/body/evidence parsing + HTTP mapping
  -> crates/use-cases/src/generations.rs
     authorization + validation + replay + version/state sequencing
  -> crates/application-ports/src/generations.rs
     provider-neutral generation application contract
  -> crates/cloudflare-adapters/src/d1_profile_generation_application.rs
     D1 idempotency + existing governed generation mutations/visibility query
  -> crates/cloudflare-adapters/src/d1_profile_generations.rs
     accepted atomic D1 state machine
```

Concrete D1 generation construction belongs only in the Worker composition root. The Worker transport does not own D1 generation/idempotency repositories, governed mutation DTOs, SQL, or provider mechanics.

## State And Version Invariants

Generation state remains limited to:

- `REGISTERED`;
- `VERIFIED`;
- `QUARANTINED`.

Two independent aggregate-version domains must not be conflated:

- verify and quarantine advance the **generation** version;
- activate and deactivate advance the **profile** version.

Activation still requires a verified generation. Quarantine still rejects an actively selected generation. Existing D1 governed commands remain the atomic source of truth for those transitions.

All version arithmetic is checked. Saturation and wrapping are forbidden.

## Replay Compatibility

The accepted generation protocol performs exact idempotency replay **before** each mutation but does not perform a second replay lookup after a write failure.

Phase 0F preserves that behavior. A concurrent/unique write conflict remains a conflict rather than being silently converted into a replay by application orchestration.

This differs intentionally from mailbox/client boundaries that already owned a post-conflict replay recheck.

## Mutation Authorization And Query Visibility

All five mutation families are tenant-owner-only and fail disclosure-neutrally before body/evidence processing for non-owners:

- register;
- verify;
- activate;
- deactivate;
- quarantine.

Visible generation GET remains available through the established owner-or-explicit-profile-grant visibility policy. Profile assignment is not authorization.

## Protocol Validation

The thin transport and application boundary preserve the accepted validation order and shape:

- malformed profile/generation path IDs -> neutral not found;
- register object key: 16–512 characters, no leading `/`, no `..`, no backslash, only ASCII alphanumeric plus `_-. / :` accepted by the existing rule;
- metadata/container digests: exactly 64 lowercase hexadecimal characters;
- verification reference: 8–256 ASCII alphanumeric / `_` / `-` / `:`;
- command request digest: existing generic 16–256 evidence rule, **not** the mailbox 64-hex rule;
- request DTOs deny unknown fields.

The visible response remains:

- `generationId`;
- `metadataDigest`;
- `containerDigest`;
- `status`;
- `version`;
- `verificationReference`.

`objectKey` is intentionally not exposed by the application read model or HTTP response.

## HTTP Result Compatibility

- register fresh/exact replay -> `201`, result `registered`, version `1`;
- verify fresh/exact replay -> `200`, result `verified`, expected generation version + 1;
- activate fresh/exact replay -> `200`, result `activated`, expected profile version + 1;
- deactivate fresh/exact replay -> `200`, result `deactivated`, expected profile version + 1;
- quarantine fresh/exact replay -> `200`, result `quarantined`, expected generation version + 1.

Stable problem taxonomy remains neutral not-found, version conflict, invalid state, conflict, integrity failure, internal failure and dependency unavailable. Adapter/storage failures are not collapsed into business not-found.

## Permanent CI Enforcement

`check-generation-worker-application-boundary.py` is enforced by the permanent Repository Quality Audit Gate. It requires:

- application-owned generation ports/use cases;
- composition-root construction of `D1ProfileGenerationApplicationRepository`;
- no direct D1/idempotency/mutation types in the Worker generation transport;
- all six generation application calls in the transport;
- the existing D1 repository/mutation state machine retained behind the Cloudflare application adapter;
- a negative fixture proving direct D1/idempotency transport is rejected.

The capability-layout policy also requires generation application symbols to be owned by `generations.rs` in both application-ports and use-cases rather than by facade `lib.rs` files.

Pure fake-port tests independently prove mutation authorization, metadata validation, exact replay, checked overflow, the no-post-write-replay invariant and member-capable visible query. Cloudflare adapter tests preserve stable public storage-error classes; native Worker and WASM checks prove the accepted composition; D1 registry/state-guard tests remain the source of state-machine and atomicity evidence.

## Non-Goals

No real object-store redesign, generation lifecycle feature, coordinator/Bridge expansion, public API feature change, remaining governance migration, or production-readiness promotion is part of this slice.

`production_ready=false` remains unchanged.

## Ordinary first opening

The five technical mutation APIs above remain owner-only. Ordinary Profile opening does not call them
as an owner or ask users to supply generation IDs, digests or registry commands. The existing Profile
Operate permission admits an active owner or an active member with an explicit PROFILE_OPERATOR grant.
The authenticated native device then uses the closed initialization protocol under the existing machine
ingress. DRAFT preparation creates a real Camouhost identity, a base-less BPGC0002 snapshot and an
immutable object; exact verification precedes the atomic register/verify/device-evidence/activate batch.
Migration0036 adds initialization evidence to the existing command journal and rechecks membership,
Profile grant, device and expected DRAFT version in the database. No second generation registry exists.

For READY profiles the same first request continues to the existing launch-authority owner without
creating a snapshot or uploading data. Every authorized user can open through their own registered
computer. Generation-specific device rows are derived execution evidence, never a creator/last-writer
business permission. CNG device trust, revocation, current Profile ACL and lease/fence remain mandatory.

A confirmed copy proves consistent browser data and an authoritative commit, not successful
website login/account status. Failed saves retain the previous confirmed generation. User-labelled
control copies remain outside this bounded implementation.

The BPGC0002 generation container is SHA-256-checked, not application-encrypted.
The existing Worker checks the authenticated actor, device, writer session, fencing
token and content digest before issuing a non-secret write-admission verdict.
The authoritative descriptor, immutable R2 object, complete SHA-256 check and D1
CAS remain required. Cloudflare R2 encryption at rest and TLS protect the provider
storage/transport boundaries; an R2 signed GET is a bearer capability exposing
plaintext to its holder. The retired root keyring is not a runtime prerequisite.
Previous BPGC0001 objects are retained without automatic conversion or deletion,
but cannot be opened by a BPGC0002-only build.

The same Core deployment closure also requires `PROFILE_LAUNCH_CLAIM_KEY`, owned by the existing
profile launch authority. Initialization commits the verified first generation before issuing its
launch claim. Claim issuance failure does not undo that confirmed generation; the next ordinary open
uses the READY path. Launch claims still use their own key; it must be provisioned
before first-open readiness is asserted, independently of R2 storage credentials.
