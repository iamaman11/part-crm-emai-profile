# Local Profile Lifecycle Boundary

**Status:** current bounded local Profile Bridge lifecycle contract  
**Production authorization:** not granted by this document

## 1. Scope

This boundary governs local materialization, exact generation selection, writer locking, browser/runtime
preflight, dirty-state preservation, clone-only recovery, quota planning and privacy-safe support metadata
for Profile Bridge.

It does not own Profile ACL, server device authorization, coordinator state, cloud generation commit or
Release/Capability admission. Those concerns are composed through their natural owners.

## 1.1. Permanent local-first crash-resilience invariant (accepted 2026-10-25)

**Local Firefox/Camoufox crash resilience is the baseline product property; verified cloud
synchronization is an additive, independently recoverable layer.** A managed browser Profile
must not become less durable or ordinarily less recoverable on the same Windows device solely
because Bridge, the coordinator, the network, or the cloud-save transport failed.

This is a **mandatory prospective invariant**, not a statement that the current shipped
Bridge already conforms. Native Firefox/SQLite session/WAL recovery is the first owned,
safe recovery mechanism for an interrupted local writer. The Bridge MUST:

- Retain the same working `user_data` bytes, including browser-managed SQLite/WAL,
  IndexedDB, extension state, session files and original runtime locks, across OS shutdown,
  Bridge crash, browser crash, and uncertain network/cloud save. No startup, updater, cache
  sweeper, re-materializer or retry may silently delete, overwrite, reset or declare that
  working state clean. Fresh on-disk evidence belongs to the local profile owner, not
  the R2 object or a hash alone.
- On next launch on the **same Windows device**, identify an active native writer by
  the browser-owned profile lock. Classify a released lock using Firefox CrashMonitor's
  `sessionCheckpoints.json`: the current session must write `profile-after-change`
  after launch; only `sessionstore-final-state-write-complete` together with a released
  native lock proves a clean close. Lock release alone is quiescence. A missing, stale,
  invalid or absent final marker is an unclean/unknown exit and enters the existing
  RecoveryRequired path. Do not inspect, supervise or kill the user browser's PID or
  process tree. Obtain fresh, currently authorized Profile/tenant/device access and
  current coordinator ownership before resuming normal browser execution. Reuse the
  original local working state **only** after checking that there is no incompatible
  newer cloud generation or competing writer and that runtime/profile identity and
  policy are compatible. Do not simply re-download the old remote generation onto
  unsynced local data.
- Reuse the browser's native crash recovery against that retained working directory
  whenever an authorized restart is safe. Clone/isolate only for destructive repair,
  forensic investigation or migration; clone-only is **not** a mandate to replace the
  everyday working profile with a fresh copy after every crash.
- Treat a transient heartbeat timeout/dependency outage as `AUTHORITY_UNKNOWN`, **not**
  affirmative lease revocation or safe `CLEAN`. Preserve native writer-lock,
  CrashMonitor-checkpoint and browser-user-state evidence. If the coordinator cannot
  prove exclusive authorization, do not issue remote commits or falsely grant a new
  writer; use an explicitly tested bounded authority-loss response that maximizes
  local state preservation. A positively revoked/stale/expired fence forbids further
  privileged writes. Do not force-terminate or supervise the ordinary user browser;
  retain its native writer lock while it remains active and block new writer admission
  and cloud publication until safe close/recovery. No unchecked offline lease
  extension, duplicate writers, hidden reconciliation, or stale token reuse.
- Separate `LOCAL_WORKING` (local browser data remains recoverable),
  `LOCAL_UNSYNCED` (local changes not yet cloud-confirmed),
  `CLOUD_VERIFIED` (authenticated immutable generation committed) and
  `RECOVERY_OR_CONFLICT` (cannot yet safely reopen/publish). These are distinct
  facts, not automatic state aliases. `Saved` requires the accepted exact
  authoritative cloud commit; a cloud hash or local snapshot alone cannot prove
  Firefox browser usability (`WORKING`).
- Make the cloud operation bounded and independent of browsing: after a verified
  quiescent snapshot boundary, stream the profile in bounded memory into an immutable
  BPGC0002 generation, exact-verify its SHA-256 storage object, CAS the active cloud
  pointer and retain recoverable prior evidence without a generation keyring. Large
  256/512 MiB profiles, quotas, 100 sequential saves and 100 profiles are
  acceptance requirements; the current 64 MiB full-RAM snapshot is not a
  compliant design.
- Retain original/uncertain local bytes until a safe, user-visible recovery or
  conflict decision is established; clean-cache/quota reclamation may touch only
  *proven* expendable copies, never a sole local working copy or unverified attempt.

**Conflict/authority boundary:** local availability is not blanket permission to start
a revoked user/device or an indefinitely offline profile. Availability can be
`RECOVERY_OR_CONFLICT` with data retained if a fresh authorization or single-writer
proof cannot be obtained. Cross-device conflict must be preserved as two durable
branches, not automatically merged SQLite or silently overwritten. This invariant
changes the *reliability target*, not the accepted ACL/CNG, fencing, CAS, identity,
provider-effect, or Production authorization owner.

**Required executable parity:** actual installed Windows, real pinned Camoufox, with
stable profile identity and fixture hashes: normal GUI close, Windows shutdown with
browser still open, unexpected power loss, abrupt browser/Bridge termination,
network outage/timeout and restoration, ambiguous PUT/commit response, exact
same-device recovery, cross-device concurrency, cold N-1/key restore, 256/512 MiB
SQLite/WAL/IndexedDB profile, 100 saves and 100 profiles. Record whether original
working bytes survive, whether normal browser recovery reopens correctly, cloud
truth, recovery steps, memory/disk overhead and any contradictory writer authority.
Green repository CI or a verified cloud object does not replace this proof.

## 1.2. Accepted offline/online and two-full-generation retention contract (2026-10-25)

This prospective contract refines the same Profile lifecycle; compliance of the
current shipping code is **OPEN** until code and installed-Windows evidence prove it.

- **Single local authority for the bytes:** persistent original `user_data` is
  mutable Firefox-owned working data, not a disposable cache or a reason to
  reject `materialization_inventory_digest` merely for changed SQLite/WAL.
  That digest already excludes `user_data/**`; retain its immutable-material
  check and independently validate pinned browser identity. A surviving
  `.profile-platform.lock` after Bridge death is unresolved evidence, not a
  permanent user-visible brick and not permission to unlink on a timer.
  Reconcile after fresh rights, coordinator writer proof, native OS handles/
  processes and the existing local lock owner; never admit a second writer.
- **One automatic save path:** witnessed normal browser close → durable
  unsynced intent → bounded BPGC0002 upload → exact R2 verification →
  authorized D1/CAS commit. When network is lost, retain original files and
  the exact attempt. On recovery while the application is alive, or on the
  *next application start* when it was not alive, the same existing owner
  automatically performs read-only exact commit observation before any
  authorized continuation. No new candidate, blind PUT or commit is
  invented after an unknown response. A stopped application cannot act on
  reconnect until it is launched; do not add a second background sync agent.
- **Steady-state retention:** no more than current immutable cloud generation
  plus **one independently verifiable/browser-proven WORKING LKG** per
  Profile; LKG may be N-k rather than chronological N−1. Full snapshots
  include cookies, WAL, IndexedDB, extension state, sessions and settings.
  One principal local working directory remains; all normal superseded
  snapshots, temporary plaintext/sealed staging and unneeded R2 full
  objects are eventually reclaimed by current generation/local-profile
  owners using verified references. Auditable *metadata* can
  remain without keeping corresponding redundant full R2 objects.
- **Safety exception to quotas:** while a save, recovery, conflict or prune
  effect is pending/uncertain, preserve all dirty, only-copy, current and
  last-working full objects. A strict two-file
  deletion rule must never destroy data in order to meet the normal budget.
  Cleanup is no-replace, crash-safe, retried and idempotent only after proving
  the exact objects expendable; never silently roll back the server pointer.

**Required tests:** offline controlled close → local unsynced → network
return → automatic exactly-one authorized cloud commit; app restart after
lost PUT/commit HTTP response → read-only exact observation before retry;
Bridge/Windows crash with persistent lock → same original Firefox directory
after fresh single-writer proof; active foreign writer/revoked ACL → bytes
retained but no launch; repeated 100 saves → settled full R2 copies
at most N+LKG, no old local full clones, last-good object independently restorable;
interrupted cleanup protects originals; 256/512 MiB snapshots retain
full browser state with bounded RAM, disk and retries.

## 2. Shipping Launch Ordering

The shipping Bridge reaches local mutation only after the remote launch authority has been redeemed and
an exact coordinator lease has been claimed:

```text
profilebridge://claim/<opaque-code>
-> strict URI parse
-> native device identity/key handle
-> machine-authenticated Control Plane redemption
-> exact tenant/Profile/device/generation/launch-intent binding
-> coordinator claim -> exact lease epoch/fence
-> open exact materialized generation
-> acquire local writer lock
-> validate materialization + runtime + network preflight
-> start the Camouhost IPC sidecar -> official Camoufox SDK/Playwright persistent context
-> Firefox browser process
```

The claim URI is a bounded one-time handoff, not a local authorization source. Local code does not choose
a different Profile, generation or trusted device after redemption.

There is one shipping executable/composition path. Synthetic binaries/fakes may exist only behind an
explicit test-only feature and must remain production-unreachable.

## 3. Safe Materialization Root

A local root must be absolute, must be a real directory rather than a symbolic link, and must contain the
owned root marker. A non-empty unmarked directory is rejected rather than silently adopted.

New generation paths use full SHA-256 digests: a domain-separated, NUL-delimited tenant/Profile
scope and a domain-separated generation ID. The scope is split into two directories:

```text
<marked-root>/<scope[0..32]>/<scope[32..64]>/<generation-digest>/
```

This keeps browser paths short regardless of ID lengths; full IDs still own server, snapshot and
authorization identity. The validated workspace carries those typed IDs from its root owner;
preflight, network and save consumers never reconstruct identity from directory names.
Snapshot publication uses the same path owner and preserves the profile parent of existing sidecars.
There are no junctions,
short-name aliases or truncated identity hashes. The three-level depth preserves root-scoped writer
admission and update quiescence. Existing ID-shaped directories contain persisted user/recovery data:
lookup may read them only when no compact target exists; new creation rejects an existing legacy
target instead of shadowing it. No automatic move/delete occurs. This read-only predecessor is retired
only after those directories have been explicitly recovered/migrated or removed by their data owner.

Each generation carries the expected owned marker. Existing unexpected targets, symlinked path
components, missing markers and marker mismatch fail closed. Email addresses and user-selected labels
are never path segments.

## 4. Bridge Writer Lock

Profile Bridge owns only its application lock. Acquisition uses atomic create-new semantics and records
the typed device ID plus lease epoch. A second writer receives `LockBusy`.

Release is explicit and verifies exact ownership before deleting the Bridge-owned lock. There is no
automatic `Drop` cleanup that could silently declare a crashed writer clean.

Browser-owned lock files such as `.parentlock`, `parent.lock` and `lock` are ordinary browser state and
are never deleted merely to acquire ownership. Ambiguous writer state fails closed as busy/recovery.

The coordinator lease is acquired before the local writer lock; launch failure after either acquisition
runs bounded cleanup in reverse ownership order. Unresolved cleanup blocks a later session rather than
creating parallel ownership.

## 5. Pinned Materialization And Runtime Preflight

A shipping launch does not approve arbitrary local runtime bytes merely because they can be hashed.
The selected local runtime manifest/inventory must match the authoritative browser materialization
identity for the exact redeemed generation before process start.

The installed runtime inventory is fully verified before device authentication and launch-claim
redemption, so this filesystem work does not consume the short coordinator launch-intent lifetime.
Runtime selection is independent of actor/Profile/generation; their exact compatibility binding is
still enforced by the preflight below. A rejected runtime cannot consume the claim, acquire a lease
or start the browser. Claim/session lifetimes and replay protection are unchanged.

The accepted preflight binds at least:

- exact tenant/Profile/generation workspace identity;
- exact device and local writer epoch;
- expected browser identity compatibility version;
- expected runtime version and runtime inventory digest;
- exact runtime entrypoint/runtime-lock bytes;
- expected fingerprint configuration/probe identity;
- current bounded network identity observation under the accepted network policy.

Any missing, stale or mismatched binding fails before real browser launch. Runtime/process configuration
is an outer adapter concern and may not weaken the materialization identity comparison.

Exact saved configuration and runtime integrity are distinct from complete observed fingerprint
equality. Before navigation, the existing typed domain owner rejects a wrong browser/OS identity.
For a new native Camoufox profile, the official SDK generates the fpgen fingerprint and
materializes its own startup preferences once. Rust stores the canonical `camoufox-config.json`
as the identity commit marker and a bounded, host/runtime-bound
`camoufox-sdk-replay.json` projection of that SDK output. The replay projection contains the
original fpgen input and Camoufox-only startup chunks/preferences, **not** the inherited process
environment, proxy credentials, executable path or local profile path. The standard Playwright
proxy launch option is rehydrated from the current protected proxy config in process memory only.
A repeat Open on the same host/runtime uses the SDK's public `from_options` entrypoint without
running the host GPU probe again. A changed machine/runtime uses the official SDK's normal
saved-config launch path; corrupted or inconsistent replay bytes fail closed. The SDK, not
ProfileBridge, decides
whether cross-host canvas masking is necessary. The projection is not a new identity or Sync
authority, and the normal browser file-lock and Close/Sync boundaries remain unchanged.
Differences in hardware, display/DPR, WebGL capabilities, fonts, locale or speech voices are diagnostic
for ordinary profile launch; they neither rewrite saved identity nor certify fingerprint equality.
An explicitly observed lack of WebGL is permitted; missing or malformed observation is not evidence
of a compatible runtime. The supported headful platform, usable display/process/filesystem and clock
requirements remain enforced. Strict fingerprint comparison remains available for certification.

## 6. Native Browser Lifecycle Observation And Coordinator Heartbeat

The existing Windows `shipping_composition` is the shipping lifecycle, closed-Sync and recovery
composition root. It constructs concrete adapters and calls the bounded local/Sync owners;
`main.rs` only dispatches commands and does not duplicate their algorithms. The historical
`ProfileBridgeOperator` is compiled only for tests/synthetic fixtures and is not a shipping caller.

Shipping composition preserves typed runtime failures through the CLI. Safe user diagnostic
codes identify the failed phase; closed owner outcomes preserve cleanup/recovery details without raw
claims, profile data or local paths. Close-observation failure never fabricates a controlled close.


**Accepted separation of responsibilities — lease != save trigger (2026-10-25):**

1. Coordinator heartbeat is a minimal, bounded, server-authoritative renewal of
   the **currently active** device/session/epoch/fence and single-writer lease.
   Its only outcomes are confirmed renewal, confirmed refusal/loss, or
   transport/dependency uncertainty. It is neither a browser-close observer,
   a profile-dirty signal, nor permission to publish an otherwise unverified
   generation. Do not introduce per-file/polling cloud sync or duplicate leases.
2. Camouhost holds the official Camoufox SDK/Playwright persistent context for
   the user session, but sends no page, DOM, JavaScript, tab or navigation
   commands. Bridge passively observes the native browser lock and Firefox
   CrashMonitor checkpoint; it does not inspect or kill the Firefox PID. A clean
   close requires the current session's `profile-after-change` checkpoint (written
   after launch), `sessionstore-final-state-write-complete`, and a released
   native writer lock. Lock release alone is not a clean-close witness. This
   positive witness is the **automatic** save trigger: retain the same working
   `user_data` and durable unsynced intent, then perform verified generation
   upload, storage verification, authoritative CAS/commit, and truthful status.
   The entire save must still have **fresh** allowed ownership/effect authority.
   Do not wait for a heartbeat tick to notice close, and do not equate a
   completed close with `Saved`.
3. Unexpected browser/Bridge exit, Windows shutdown or sudden power loss is
   **not** a controlled-close witness and cannot guarantee immediate cloud
   upload. The original local working bytes, Firefox WAL/session state and
   unsynced/recovery evidence survive; on restart, fresh native-lock/checkpoint, device,
   ACL, coordinator, active-generation and conflict checks decide whether
   same-directory native Firefox recovery or an authorized deferred save can
   proceed. No fresh cloud download may overwrite unsynced local state.
4. During transient coordinator timeouts or HTTP 5xx, do not assert a revoke,
   invent a successful renewal, change the expiry, or discard local bytes.
   Permit at most a **bounded** same-idempotency retry before an
   `AUTHORITY_UNKNOWN` quiescence/recovery boundary; no unproven remote
   publication or second writer. An explicit 401/403/409, confirmed fence
   replacement/revoke, or passed authoritative expiry requires stop/fencing,
   with safe graceful close where possible. A browser close during uncertain
   authority retains unsynced files rather than performing a speculative save.
5. The UI must distinguish browser closed, locally recoverable/unsynced,
   cloud-verified saved, and recovery/conflict; heartbeat acknowledgements,
   HTTP request completion and the CrashMonitor close checkpoint are **not**
   `Saved` proof. Remote N-1 and independently recoverable keys remain required.

**Required regression proof:** independently simulate normal close with
healthy lease (single upload/commit and truthful `Saved`), long live browsing
with many heartbeats but no close (no save), close racing with uncertain
heartbeat (no stale publish; local bytes retained), short transport flap and
5xx (same command/idempotency retry, no fabricated renewal), explicit
401/403/409/stale fence/two-device contest (no unauthorized writes), Windows
shutdown/kill/crash (native same-directory recovery after fresh authorization,
no deleted WAL/SQLite), and a lost upload/commit response (exact authorized
reconciliation, no duplicate generation and no false `Saved`). Deterministic
unit/integration tests are necessary; installed Windows and current authorized
staging proof remain mandatory to close #802.

While a browser is active:

1. the native browser writer lock remains held for the exact active workspace;
   the SDK owner/Bridge IPC sidecar is session-bound. No page-inspection or
   navigation commands are sent, and the Bridge does not inspect or monitor the
   Firefox PID/process tree;
2. the Bridge heartbeats the exact coordinator lease/session/epoch/fence;
3. heartbeat success preserves ownership;
4. a released native lock without the current-session final checkpoint is an
   unclean exit; preserve working Profile files and record recovery without
   deleting native Firefox WAL/session data;
5. transport timeout/dependency failure alone does not prove fence revocation: it
   enters explicit uncertain-authority handling, preserves local bytes, forbids
   unproven cloud commit and does not claim a Clean release;
6. proven lease revocation/expiry/loss of exclusive writer authority forbids further
   privileged cloud writes and new writer admission. Do not force-kill the ordinary
   user browser; its native lock keeps the workspace busy until it closes. No
   second writer is admitted.

A failed force termination, local-lock release or coordinator release is retained as explicit cleanup
failure and blocks new ownership until recovered.

## 7. Deterministic Inventory

Inventory recursively accepts regular files and directories only. It rejects symbolic links,
non-UTF-8/unsafe relative paths, special files, excessive path length and excessive file count.

Entries are deterministic and contain relative path, byte length and content digest. Security-critical
runtime/generation identities use their accepted cryptographic/versioned contracts; older local
repository-test identities are not promoted into cryptographic authority merely by reuse.

Bridge control files are excluded from logical browser inventory. Browser-owned lock files remain part
of browser state.

## 8. Shipping Windows native state contract

The shipping Windows path composes existing owners, without a second global FSM:

- Camoufox / official Playwright alone launches and closes Firefox; Ready and Close events are SDK evidence.
- ProfileBridge owns the local OS admission, native dirty bytes, and the inline closed Sync.
- D1 alone selects exact VERIFIED CURRENT; neither Python exit nor a clean local file handle is a cloud Save receipt.

Observed progression:

    LOCAL_CLEAN / DIRTY_RECOVERABLE
      -> STARTING (Rust OS admission + inherited Windows child launch guard)
      -> BROWSER_READY (official Playwright event)
      -> BROWSER_CLOSED (SDK observation and native Firefox writer release)
      -> DIRTY_CLOSED (original .local-unsynced marker)
      -> SYNCING (same Rust owner; exact SHA-256 generation successor)
      -> CURRENT_CONFIRMED (D1 receipt and durable clean marker)

An observed native writer that exits **before BrowserReady** has a distinct recoverable diagnostic
once a second independent OS-lock check proves it is gone. The original dirty files remain, no
automatic cloud Sync runs, and an ordinary subsequent Open/Close may recover them. If the writer
is still live/unknown, startup stays unconfirmed and retains native admission. A post-Ready
close without the final-close witness remains RECOVERY_REQUIRED. The startup deadline bounds
foreground observation without terminating a user browser.

The spawned Python owns a Win32 FILE_SHARE_NONE handle for the OS-only .profile-platform.launch-admission file outside browser snapshots. This kernel guard survives an OS-killed Rust parent while the child remains alive. A new Open, closed Sync, Restore, installer activation or local Delete cannot proceed solely because Firefox parent.lock is temporarily absent. The guard disappears when its last native handle closes; no PID-based state manager or new cloud authority is introduced.

A Save becomes confirmed only after the existing exact D1 CURRENT proof and durable local marker update. Failed or ambiguous Save retains its original native bytes and pending descriptor for the same existing recovery path.

## 9. Local crash recovery and clone-only destructive repair

An interrupted Firefox writer does not automatically mean its local working profile is
corrupt. Before any repair or replacement, preserve the original bytes and prove both
native Firefox writer release and absence of any inherited Python launch guard.
Official Playwright Close evidence plus the native file handle determine the
confirmed path. A temporarily absent parent.lock during delayed startup is not
proof of quiescence; do not use browser PID or force termination as the normal proof. Current device/user/tenant
rights must be valid, there must be no competing writer or unhandled remote successor,
and the pinned runtime must safely attempt Firefox's normal SQLite/WAL/session recovery
on the same working directory.

**Clone-only applies to destructive repair/migration/forensics**, not to every ordinary
same-device crash restart. If repair is needed, a fresh recovery clone records
source inventory, copies accepted entries and proves source/clone integrity. Browser
database semantic repair only runs on the isolated candidate, never silently changes
the last confirmed cloud generation or destroys unsynced local work.

When authorization, cloud predecessor/successor or ownership is unresolved, the local
bytes stay available for controlled recovery but a normal browser writer is **blocked**
until the correct authority can be established. This is a known usability gap in
current shipping code, not permission to bypass existing fences.

## 10. Forgotten-Window And Quota Policy

### Explicit READY local-copy removal for cold Restore (B0 / #870)

A tenant owner may deliberately discard one **clean, closed** local READY CURRENT
while retaining the original authenticated VERIFIED cloud generation. This is
not automatic quota eviction, normal Open, terminal Profile deletion, or browser
tab management. The CRM requires an explicit confirmation; the installed Windows
Bridge independently requires a default-NO native confirmation, its bound actor/
tenant and signed device-session readback of the **exact current READY version
and VERIFIED generation**, and its existing OS admission/native Firefox lock checks.
Clean READY eviction shares the root admission with other Profiles but takes
exclusive Sync and writer admission for the **selected** Profile; the installer
retains exclusive root activation. An unadmitted legacy local copy without a
per-generation lock still requires exclusive root admission against old writers.
A live foreign Profile is not a deletion blocker when target-scoped admission
proves the selected Profile quiescent. The existing local marker must name that
same generation as both CURRENT and base at the same version, with no pending
Sync, dirty marker or unresolved Bridge writer. Any unknown/mismatched state
preserves the files.
The cloud generation and Profile status never change. A subsequent normal Open
uses the already accepted cold Restore path. Terminal DELETED cleanup remains
separate and retains its own semantics.

Forgotten-window thresholds are strictly ordered and bounded. Clock regression fails closed. An active
session progresses from no action to warning, drain and hard-stop decisions without inventing a second
ownership authority.

Quota planning selects only unlocked `SYNCED_EVICTABLE` generations. `IN_USE`, `DIRTY_LOCAL`,
`RECOVERY_REQUIRED`, `QUARANTINED` and locked generations are never broadened into eviction candidates
when space is insufficient.

## 11. Privacy And Secret Boundary

Support summaries contain aggregate local state/failure metadata only. They do not emit Profile contents,
paths, credentials, proxy secrets, device private keys or launch claim material.

The one-time claim remains redacted in domain/debug formatting and is exposed only through the narrowly
named transport serializer. Native machine transport sends the redemption JSON body through stdin to the
owned HTTPS client process rather than placing raw claim material in process arguments. Application
errors remain generic and must not echo the claim.

## 12. Permanent Evidence

Repository and protected CI prove the boundary at multiple tiers:

- local lifecycle and writer-lock positive/negative tests on Linux/Windows;
- runtime/materialization mismatch tests;
- operator tests for exact launch intent, lease binding, heartbeat loss, crash cleanup and unresolved
  cleanup blocking;
- shipping machine-client tests for redemption -> coordinator claim -> heartbeat -> release and stale
  fence rejection;
- production-boundary checks rejecting claim-only success, direct duplicate process execution, extra
  shipping binaries and production-reachable synthetic runtime;
- real Camoufox cold-launch/managed IPC proof on exact source;
- Windows release Bridge build/regression proof.

These are repository/candidate proofs. Trusted installer/signing/distribution/updater/rollback and exact
environment authorization remain separately owned later release stages; their absence may not be hidden
by claiming repository tests are Production evidence.

## Windows first installation and delivery integrity

The existing Release Set Build is the sole publication owner. Assembly emits the exact eight
aggregate inputs; its final Windows job adds detached CMS and `ProfileBridgeSetup.exe` **before**
publishing the complete ten-asset immutable release. Heavy runtime components are reused by exact
content identity. Partial installer/signature pairs fail materialization; historical deployed
aggregates remain readable for known-good evidence without being upgraded to installer proof.

For initial staging installations the OS installer is intentionally unsigned. The user accepted
possible Windows warning/blocking; no paid subscription, certificate/root-store import, certificate
user enrollment or security-setting override is part of the path. Initial bootstrap authenticity
comes from the canonical HTTPS application and protected GitHub immutable publication. This does
not provide Windows verified-publisher identity or promise installation on every Windows policy.

Application delivery integrity remains mandatory: exact manifest bytes, one CMS SHA-256 signature,
exact pinned certificate and Rust `TrustedSignerSet` admission/rotation/revocation, sequence/replay
floors, checked component digests, archive admission and guarded activation. This application key
is separate from the user's non-exportable CNG device key and Cloudflare human identity. The CMS
adapter does not consult Windows CA trust, mutate certificate stores or enroll a machine certificate.
Verification calls Windows Crypt32 directly through the isolated native platform adapter. It starts
no PowerShell process and creates no signature scratch files. Exactly one signer, SHA-256 and the
application-admitted certificate pin remain mandatory; malformed, tampered, weak-digest and multiple-
signer inputs fail closed. PowerShell signing remains confined to CI and ephemeral test-fixture creation.

`scripts/windows-delivery-sign.ps1` is a CI-only cryptographic effect adapter, called only by the
accepted-main protected publication job. The staging signing key is injected solely into its step,
imported with EphemeralKeySet, never logged or written to disk; the six-calendar-month credential is persisted
in Vault before GitHub binding. Missing/expired key or failed signature stops publication. No CMS
fallback exists. Future signer rotation remains an explicit `TrustedSignerSet` operation, not an
implicit download of new trust. This adapter grants no candidate adoption or provider deployment.

`scripts/windows-delivery-publication.py` remains a deterministic renderer/transport adapter. Its
installer-component consumer checks the exact Release Set archive size/hash, closed two-file ZIP
inventory and component-manifest source/digest before extracting the bounded executable. Filesystem
and child-process effects belong only to rendering and isolated synthetic compiler/native proofs;
there is no network, credential, runtime-policy or provider mutation authority. Native delivery
owners still decide admission. These are durable consumers, not a transitional parallel installer.

Local/hosted tests prove real pinned CMS acceptance and tamper/unknown-key/unsigned rejection,
repeatable signing, production wizard compilation without an OS signing service and native rejection
before registry/installation effects. They do not substitute for clean-Windows hosted B7 installation,
connection, first generation, launch, save and reopen.

## V2.3E / #802: authoritative local readiness and saved bytes

A directory or generation marker alone is never reusable proof. The single authoritative-open
owner checks the host-local materialization binding (typed tenant, Profile, selected generation,
portable browser identity and immutable-input inventory). For a verified existing binding with
matching digest, reopening the **server-selected** generation is a cache reuse and does not
download the object. A different cached generation, regardless of mtime, is not selected.

A missing binding on an existing generation is **not** permission to delete or adopt data.
With the currently claimed coordinator lease and exact local device/epoch lock, the existing owner
requests the exact current VERIFIED server descriptor and validates its full
BPGC0002 identity, size, SHA-256 and BPGW snapshot before local publication.
Recovery of host-local binding is permitted only when a full byte-for-byte comparison, including
mutable `user_data`, succeeds with no Firefox writer lock. Diverging local bytes and uncertain
locks are retained and produce a typed recovery refusal. Malformed/foreign binding evidence is
not silently repaired. A missing canonical generation is materialized only through the existing
staged snapshot owner with portable identity and sidecar evidence prepared before publication.
A pre-publish failure never makes the canonical path Ready; an exact retry remains supported.

Initial generation cloud commit precedes local binding persistence. Once the server has
confirmed its immutable generation, an error writing the local binding or releasing the Bridge
lock must **retain** the canonical workspace and never run destructive rematerialization cleanup.
The next authorized open still resolves the authoritative generation from the server.

Delivery health is an installation/activation fact, not a profile outcome. Existing-profile
launches start the durable attempt at the managed-runtime boundary **after** profile/cache/network
preflight and **before** the first possible runtime spawn. First-generation preparation uses the
same installed runtime owner around identity materialization. Pre-runtime profile refusal must
not consume PendingHealth; an attempt already marked HealthAttemptStarted cannot be silently
declared Healthy. Actual spawn/IPC failure remains recovery.

No new state database, status service, source of identity, schema or user-access bypass is added.
This section describes the source contract; CI and hosted runtime tests are not a claim of
installed Windows save/reopen success.

## Profile cleanup after interrupted Save and terminal deletion

- Concern and failed scenario — #870. A verified predecessor has no retirement intent after an interrupted proof. Deleted profiles can leave clean caches on a bound PC.
- Natural owners — D1 catalog and successor journal, existing signed Bridge ingress, Windows MaterializationRoot, existing minute Worker.
- Predecessor and files to remove — replace duplicated local clean checks with one guarded removal. No second cleaner or queue.
- Dependency direction — authenticated discovery reads D1. Bridge checks exact local state, repeats existing proof or terminal readback. Only existing admission and delayed exact-key retirement may delete R2 objects.
- Public contract — additive machine-only cleanup discovery on the existing HttpProfileRuntimeLaunch surface. No breaking change. Capability lifecycle/profile impact NONE. Existing effective set and selectors unchanged.
- Work per pass — after Save or a clean status check, read device-specific hints in pages of 64. Attempt up to four clean terminal caches and one additional cold proof. A later pass can revisit skipped candidates.
- Data migration and provider mutation — none in this source change. No automatic release, staging, installation or production change.
- Non-goals — no prefix deletion, daemon, new persisted state, transfer of delete authority to UI or change to explicit discard.
- Positive acceptance — rediscover skipped predecessors after a later successful operation, validate exact confirmed deleted cache before removal, keep existing delayed retirement.
- Negative acceptance — reject foreign scope, missing or changed authority, dirty, pending, busy, stale and unknown local state. Discovery failure cannot revoke Save.
- Recovery — older clients continue the existing explicit operations. Missing server support defers automatic work. An older client can still restore active CURRENT.
