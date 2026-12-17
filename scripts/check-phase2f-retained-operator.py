#!/usr/bin/env python3
"""Phase 2F ownership guard for the accepted native Camoufox/Playwright model.

The predecessor RetainedDirtyClose operator is a synthetic/unit-test fixture,
not the user-facing browser or Save owner. Guard the real shipping Open/Close/
Sync chain instead of requiring the retired production operator to return.
"""

from __future__ import annotations

import argparse
import re
from pathlib import Path

SOURCES = {
    "cli": "apps/profile-bridge/src/main.rs",
    "shipping": "apps/profile-bridge/src/shipping_composition.rs",
    "local": "apps/profile-bridge/src/local_browser_open.rs",
    "native": "runtime/camouhost/native_process.py",
    "adapter": "runtime/camouhost/real.py",
    "operator": "apps/profile-bridge/src/operator_flow.rs",
    "locks": "apps/profile-bridge/src/local_profile/quiescence.rs",
    "generation": "apps/profile-bridge/src/generation_initialization.rs",
    "authoritative": "apps/profile-bridge/src/authoritative_generation.rs",
}


def function_body(source: str, marker: str) -> str:
    start = source.find(marker)
    if start < 0:
        return ""
    opening = source.find("{", start)
    if opening < 0:
        return ""
    depth = 0
    for index in range(opening, len(source)):
        if source[index] == "{":
            depth += 1
        elif source[index] == "}":
            depth -= 1
            if depth == 0:
                return source[opening : index + 1]
    return ""


LOCK_ACQUIRE = "BridgeWorkspaceLock::acquire_or_recover_interrupted("
LOCK_BINDING = re.compile(
    r"\blet\s+(writer|guard|lock)\s*=\s*" + re.escape(LOCK_ACQUIRE)
)


def guarded_effect(body: str, effect: str, *, require_native_gate: bool = False) -> bool:
    """Every matching filesystem effect must stay inside its own existing OS lock.

    This checks the ordering (acquire -> native file proof -> effect -> release),
    not the number of scopes; retries and exact-Commit reconciliation can add
    legitimately guarded operations without introducing another lock owner.
    """
    positions = [match.start() for match in re.finditer(re.escape(effect), body)]
    if not positions:
        return False
    admissions = list(LOCK_BINDING.finditer(body))
    for position in positions:
        earlier = [match for match in admissions if match.end() <= position]
        if not earlier:
            return False
        admitted = earlier[-1]
        name = admitted.group(1)
        release = re.compile(r"\b" + re.escape(name) + r"\s*\.release\s*\(")
        inside = body[admitted.end():position]
        # The latest matching admission must still be live at the effect.
        if release.search(inside):
            return False
        if require_native_gate and "browser_writer_locks_absent(" not in inside:
            return False
        rest = body[position:]
        released = release.search(rest)
        if released is None or LOCK_BINDING.search(rest[:released.start()]):
            return False
    return True


def guarded_effects(body: str, effects: tuple[tuple[str, bool], ...]) -> bool:
    return bool(body) and all(
        guarded_effect(body, effect, require_native_gate=native)
        for effect, native in effects
    )


def mutate_one_admission(source: str, marker: str, ordinal: int) -> str:
    """Negative fixture: bypass exactly ONE scoped recovery admission."""
    body = function_body(source, marker)
    admissions = list(LOCK_BINDING.finditer(body))
    selected = admissions[ordinal]
    original = body
    body = (
        body[:selected.start()]
        + body[selected.start():selected.end()].replace(
            LOCK_ACQUIRE, "BridgeWorkspaceLock::acquire("
        )
        + body[selected.end():]
    )
    return source.replace(original, body, 1)


def mutation_guard_coverage(
    sources: dict[str, str],
    owner: str,
    marker: str,
    expected_failure: str,
) -> list[str]:
    """Removing ANY admission from a protected phase must fail the gate."""
    failures: list[str] = []
    body = function_body(sources[owner], marker)
    count = len(list(LOCK_BINDING.finditer(body)))
    if count == 0:
        return [f"negative fixture has no admissions: {owner}/{marker}"]
    for ordinal in range(count):
        changed = dict(sources)
        changed[owner] = mutate_one_admission(sources[owner], marker, ordinal)
        if not any(expected_failure in failure for failure in check_sources(changed)):
            failures.append(
                f"unguarded phase unexpectedly accepted: {owner}/{marker} #{ordinal + 1}"
            )
    return failures


def check_sources(sources: dict[str, str]) -> list[str]:
    failures: list[str] = []
    cli = sources["cli"]
    shipping = sources["shipping"]
    local = sources["local"]
    native = sources["native"]
    adapter = sources["adapter"]
    operator = sources["operator"]
    locks = sources["locks"]
    generation = sources["generation"]
    authoritative = sources["authoritative"]

    for required in ("BridgeCommand::InitialProfile(intent)", "BridgeCommand::SyncClosed(intent)",
                     "run_closed_profile_sync(&intent)", '"--sync-closed"'):
        if required not in cli:
            failures.append(f"shipping Bridge CLI lost single native Open/Sync dispatch: {required}")

    initial = function_body(shipping, "fn run_initial_attempt(")
    local_open = initial.find("crate::local_browser_open::open_with_before_launch_and_after_close(")
    # The outer shipping operation admission and exact cloud lease survive
    # native writer release; Save is still admitted only by a proven Close.
    confirmation = initial.find("if native_close_admits_automatic_sync(&open_result)", local_open)
    sync_handoff = initial.find("run_closed_sync_with_admission(", confirmation)
    if (
        local_open < 0
        or confirmation < local_open
        or sync_handoff < confirmation
        or "start_sync_after_close(" in initial
    ):
        failures.append("normal native Open must sync only after verified Close")
    if "result.map_err(ShippingCompositionError::LocalOpen)" not in initial:
        failures.append("abnormal adapter exit must retain the same fail-closed Sync handoff")

    closed = function_body(shipping, "fn run_closed_sync_with_admission(")
    file_gate = closed.find("wait_for_native_writer_release(")
    save = closed.find("sync_after_native_close(")
    if file_gate < 0 or save < file_gate:
        failures.append("native file-release proof must precede the existing closed-profile Sync")
    if 'workspace.path().join(".local-unsynced")' not in closed:
        failures.append("the existing persistent dirty marker must govern pending cloud Sync")
    if "loop {" not in closed or "next_sync_retry_delay" not in closed:
        failures.append("the existing closed Sync process must retain bounded recovery retries")
    if "ClosedSyncAdmission::try_acquire(&initial)" not in function_body(shipping, "pub fn run_closed_sync("):
        failures.append("one whole-operation per-profile OS Sync owner is required")
    explicit_sync = function_body(shipping, "pub fn run_closed_sync(")
    owned_sync = function_body(shipping, "fn run_closed_sync_owned(")
    if not re.search(
        r"run_closed_sync_owned\(\s*intent,\s*&binding,\s*&root,\s*"
        r"&config\.control_plane_origin,\s*sync_owner,\s*None,\s*&mut SaveReopenGate::default\(\),?\s*\)",
        explicit_sync,
    ) or not re.search(
        r"run_closed_sync_with_admission\(\s*intent,\s*binding,\s*root,\s*origin,\s*"
        r"None,\s*&mut SaveReopenGate::default\(\),?\s*\)",
        owned_sync,
    ) or "ClosedSyncAdmission::try_acquire(" in owned_sync or not (
        0 <= owned_sync.find("run_closed_sync_with_admission(")
        < owned_sync.find("drop(sync_owner)")
        < owned_sync.find("finish_cleanup(")
    ):
        failures.append("native closed Sync and Open must share the same Sync implementation")

    cleanup = function_body(shipping, "fn finish_cleanup(")
    if not (
        0 <= sync_handoff < initial.find("drop(operation)") < initial.find("finish_cleanup(")
        and 0 <= cleanup.find("if let Some((generation, version)) = &confirmed")
        < cleanup.find("try_admit_retirement_after_confirmed_save(")
        < cleanup.find("crate::profile_cleanup::resume(")
    ) or any("try_admit_retirement_after_confirmed_save(" in caller
             or "crate::profile_cleanup::resume(" in caller for caller in (initial, owned_sync)):
        failures.append("native cleanup must follow owner release and preserve confirmed Save proof")

    recovery = function_body(shipping, "fn recover_save_after_reconnect<")
    retained = initial[initial.find("if let Err(error) = &completed"):initial.find("drop(operation)")]
    if not (
        0 <= retained.find(".quiesce()")
        < retained.find("owner.stop_for_reconnect()")
        < retained.find("recover_save_after_reconnect(")
        < retained.find("owner.reconcile_closed_lease(&effective)")
        < retained.find("run_closed_sync_owned(")
        < retained.find("operation,")
    ) or "drop(retained)" in retained.split("run_closed_sync_owned(", 1)[0] or not (
        0 <= recovery.find("wait_for_save_reconnection(")
        < recovery.find("reconciled?")
        < recovery.find("resume_closed_sync()")
    ) or "reconcile_owner)" not in recovery:
        failures.append("reconnect must retain the original closed admission and reconcile its exact lease before Sync")
    if "attempt >= MAX_CLOSED_SYNC_ATTEMPTS" not in closed:
        failures.append("closed Sync must stop after bounded retries and preserve local evidence")
    if "BRIDGE_CLOUD_SYNC_STOPPED" not in closed:
        failures.append("bounded Sync failure must be visible in typed diagnostics")
    for required in ("seal_closed_workspace_streaming(", "publish_closed_streamed_successor(",
                     "sync_closed_local_draft("):
        if required not in shipping:
            failures.append(f"single existing snapshot/cloud Save owner missing: {required}")

    opened = function_body(local, "fn open_under_profile_admission(")
    session = function_body(local, "pub(crate) fn open_with_before_launch_and_after_close(")
    if "ClosedSyncAdmission::try_acquire(&workspace)" in session or "after_close(result)" not in session:
        failures.append("native Open must not inherit cloud Sync admission")
    if "BridgeWorkspaceLock::acquire_or_recover_interrupted(&workspace" not in opened:
        failures.append("native Open must retain exclusive browser writer while Firefox lives")
    marker = opened.find("mark_local_unsynced(workspace.path())")
    launch = opened.find("run_python(", marker)
    launch_call = opened[launch : launch + 256] if launch >= 0 else ""
    if (
        marker < 0
        or launch < marker
        or '"--local-open"' not in launch_call
        or "before_launch" not in launch_call
    ):
        failures.append("durable local dirty evidence and health handoff must precede native browser launch")
    if "windows_delivery_runtime" in local.split("#[cfg(test)]", 1)[0]:
        failures.append("local Open must not own Windows delivery health state")
    if "BridgeWorkspaceLock::acquire_or_recover_interrupted(&workspace" not in opened:
        failures.append("native Open must hold the existing per-profile OS admission through the shared recovery owner")
    lock_admission = function_body(locks, "pub(crate) fn acquire_or_recover_interrupted(")
    if (
        "Self::acquire(workspace, device_id, epoch)" not in lock_admission
        or "Self::recover_interrupted_launch(workspace, device_id, epoch)" not in lock_admission
    ):
        failures.append("native Open must hold the existing per-profile OS admission through the shared recovery owner")
    recovery = function_body(locks, "pub(crate) fn recover_interrupted_launch(")
    if (
        "generation.try_lock().map_err(map_try_lock_error)?" not in recovery
        or "browser_writer_locks_absent(workspace)" not in recovery
        or "filesystem::BridgeWorkspaceLock::replace_interrupted(" not in recovery
    ):
        failures.append("native Open must hold the existing per-profile OS admission through the shared recovery owner")
    if opened.count("browser_writer_locks_absent(&workspace)") < 2:
        failures.append("native Open must verify the existing Firefox file-access gate")

    draft = function_body(generation, "pub fn sync_closed_local_draft<")
    ready = function_body(shipping, "fn sync_closed_ready_with_rebase(")
    # DRAFT retry now uses the immutable retained object. It never clears
    # a Prepared descriptor just to rebuild an object with the same identity.
    draft_effects = (
        ("digest_closed_workspace_streaming(&workspace, &inventory)", True),
        ("seal_closed_workspace_streaming(", True),
        ("root.set_profile_current_pending_sync(&workspace", True),
        ("finish_pending_sync_under_writer(root, &current", True),
    )
    ready_effects = (
        ("digest_closed_workspace_streaming(&workspace, &inventory)", True),
        ("seal_closed_workspace_streaming(", True),
        ("root.set_profile_current_pending_sync(&workspace", True),
    )
    pending_recovery = function_body(shipping, "fn reconcile_pending_current(")
    pending_read = ready.find(".download_capability(&intent.tenant_id, &intent.profile_id)")
    pending_delegate = ready.find("reconcile_pending_current(")
    pending_replay = ready.find("ClosedProfileEncryptedStream::open_retained(")
    pending_exact_gate = pending_recovery.find("if !pending_descriptor_matches_current(pending, current)")
    pending_refusal = pending_recovery.find("return Err(ClosedReadySyncError::VersionConflict)")
    pending_no_match = pending_recovery.find("return Ok(None)")
    pending_lock = pending_recovery.find(LOCK_ACQUIRE)
    pending_marker = pending_recovery.find("if active.pending_sync() != Some(pending)")
    pending_finalize = pending_recovery.find("finish_pending_sync_under_writer(root, &active, pending)")
    publish_ready = function_body(shipping, "fn publish_prepared_ready_snapshot(")
    if (
        not guarded_effects(draft, draft_effects)
        or "ClosedProfileEncryptedStream::open_retained(" not in draft
        or "root.clear_profile_current_pending_sync(" in draft
        or not (0 <= draft.find("handoff(ClosedSnapshotBoundary::PublicationFinished)")
                < draft.find("finish_pending_sync_under_writer("))
    ):
        failures.append("closed DRAFT Sync must use the shared same-device Bridge recovery owner")
    if (
        not guarded_effects(ready, ready_effects)
        or ready.count("reconcile_pending_current(") != 1
        or not (0 <= pending_read < pending_delegate < pending_replay)
        or not guarded_effect(pending_recovery, "finish_pending_sync_under_writer(root, &active, pending)")
        or not (0 <= pending_exact_gate < pending_refusal < pending_no_match
                < pending_lock < pending_marker < pending_finalize)
        or "unmatched_pending_is_terminal_conflict(" not in pending_recovery
        or not guarded_effect(publish_ready, "finish_pending_sync_under_writer(root, &active",
                              require_native_gate=True)
        or not (0 <= publish_ready.find(".quiesce()")
                < publish_ready.find("finish_pending_sync_under_writer("))
        or ready.count("publish_prepared_ready_snapshot(") != 2
    ):
        failures.append("closed READY Sync must use the shared same-device Bridge recovery owner")
    if any("root.clear_profile_current_pending_sync(" in body
           for body in (ready, pending_recovery)):
        failures.append("READY Sync must never discard an in-flight pending descriptor based only on old CURRENT")
    if (
        "observe_current_successor_profile_version(" not in ready
        or "allow_same_device_rebase" not in ready
        or "return sync_closed_ready_with_rebase(" not in ready
    ):
        failures.append("closed READY Sync must prove one exact same-device successor before local rebase")
    candidate_recovery = ready.find("if current.generation_id() == &candidate")
    crm_projection_gate = ready.find("if workspace.profile_version() != intent.expected_version")
    version_owner = function_body(shipping, "fn confirmed_successor_profile_version(")
    if (
        candidate_recovery < 0
        or crm_projection_gate < candidate_recovery
        or ready.count("confirmed_successor_profile_version(") < 2
        or "expected_base_profile_version != local_profile_version" not in version_owner
        or ".checked_add(1)" not in version_owner
    ):
        failures.append(
            "READY exact-successor recovery must use the D1 predecessor version before the CRM projection gate"
        )
    rebase = function_body(shipping, "fn rebase_local_current_after_exact_successor(")
    if not guarded_effects(
        rebase,
        ((".update_profile_current_sync_base(", True),),
    ):
        failures.append("same-device successor rebase must change only the marker under the native writer gate")
    for required in (
        "expected_profile_version.checked_add(1)",
        "workspace.base_generation_id() != Some(base)",
        "active.base_generation_id() != Some(base)",
        '".local-unsynced"',
        "original_inventory",
    ):
        if required not in rebase:
            failures.append(f"same-device successor rebase lost its exact local preservation check: {required}")

    # The invoked finalizer must also enforce the native gate itself: the
    # READY exact-CURRENT recovery path calls it without a duplicate outer probe.
    finish = function_body(generation, "pub(crate) fn finish_pending_sync_under_writer(")
    for requirement in (
        "workspace.pending_sync() != Some(pending)",
        "browser_writer_locks_absent(workspace)",
        "root.mark_profile_current_pending_sync_committed(workspace)",
        "retire_pending_object(&committed, pending)",
        "root.clear_profile_current_pending_sync(&committed)",
    ):
        if requirement not in finish:
            failures.append(f"exact committed Sync finalizer lost its native/marker gate: {requirement}")

    # The Restore entry point must select one descriptor-verified tempfile and
    # delegate exactly once. Its obsolete buffered/materializing owner was
    # removed; the native writer gate lives in the streamed owner below.
    restore_entry = function_body(authoritative, "fn ensure_authoritative_generation_to<")
    streamed_restore = function_body(authoritative, "fn materialize_streamed_authoritative_generation<")
    if (
        "pub fn reconcile_closed_draft_with_confirmed_current<" not in authoritative
        or "pub(crate) fn reconcile_closed_ready_with_confirmed_current<" not in authoritative
        or restore_entry.count(".download_generation_object_to_temporary_file(") != 1
        or restore_entry.count("materialize_streamed_authoritative_generation(") != 1
        or ".download_generation_object(" in restore_entry
        or not guarded_effects(
            streamed_restore,
            (("verify_workspace_matches_streamed_snapshot(", True),
             ("confirm_closed_current_matches_cloud(", True)),
        )
    ):
        failures.append("confirmed-current DRAFT/READY reconciliation must use the shared Bridge recovery owner")

    # Native admission does not trust a stale CRM URI. Shipping first obtains
    # authenticated authority; the writer gate rechecks the exact local marker.
    admit = function_body(local, "fn admit_existing_workspace(")
    if (
        not admit
        or "Ok(current)" not in admit
        or "intent.expected_version" in admit
        or "intent.status" in admit
    ):
        failures.append("ordinary local Open must not depend on cloud version projection")
    recheck = function_body(local, "fn recheck_workspace_after_writer_admission(")
    for required in (
        "open_profile_current(&intent.tenant_id, &intent.profile_id)",
        "current.path() != observed.path()",
    ):
        if required not in recheck:
            failures.append(f"local Open must re-read the same physical workspace under admission: {required}")
    if (
        "current.profile_version() != observed.profile_version()" in recheck
        or "current.base_generation_id() != observed.base_generation_id()" in recheck
    ):
        failures.append("local Open must accept the latest valid local marker without a pre-Open cloud Sync")
    initial = function_body(shipping, "fn run_initial_attempt(")
    before_open = initial.split("crate::local_browser_open::open_with_before_launch_and_after_close(", 1)[0]
    if "run_closed_sync(" in before_open or "run_closed_sync_with_admission(" in before_open:
        failures.append("ordinary local Open must not trigger a pre-launch cloud Sync")
    if not (0 <= initial.find("ClosedSyncAdmission::try_acquire(&workspace)")
            < initial.find("ProfileSessionLease::acquire(") < local_open):
        failures.append("shipping Open must retain one native operation admission and profile lease")
    if "ProfileSessionLease::acquire_draft(" not in before_open:
        failures.append("DRAFT must use the same Coordinator lifetime owner")
    clean_release = re.search(r"owner\s*\.finish\(confirmed\.is_some\(\)\)", initial)
    if clean_release is None or not (
        sync_handoff < clean_release.start() < initial.find("drop(operation)")
        < initial.find(".finish()", initial.find("drop(operation)"))
    ):
        failures.append("confirmed Save must precede clean ownership release")
    for required in ("read_open_current(intent, &mut transport)", "matches_open_current(",
                     "clean_current_refresh_eligible(", "refresh_authoritative_current("):
        if required not in before_open:
            failures.append(f"native Open must select authoritative CURRENT before launch: {required}")
    if "matches_open_current(&workspace, authority)" not in opened:
        failures.append("native writer must recheck the selected CURRENT under OS admission")

    for required in ('from playwright.async_api import async_playwright',
                     'from camoufox.async_api import AsyncNewBrowser',
                     'persistent_context=True', 'self.context.on("close"',
                     'self._browser.on("disconnected"'):
        if required not in native:
            failures.append(f"official native SDK/Playwright integration missing: {required}")
    for forbidden in ("WindowsBrowserExitWitness", "has_visible_window(",
                      "EnumWindows(", "sessionCheckpoints.json", "context.close("):
        if forbidden in native:
            failures.append(f"custom native browser lifecycle is forbidden: {forbidden}")

    if 'return asyncio.run(run_local_profile(Path(sys.argv[2]), config, first_run))' not in adapter:
        failures.append("user-native adapter must select exactly the local SDK path")
    if 'print("user-native runtime requires --local-open"' not in adapter:
        failures.append("user-native path must reject the legacy automation IPC")

    if '#[cfg(any(test, feature = "synthetic-test-bin"))]\npub struct ProfileBridgeOperator' not in operator:
        failures.append("retired operator must remain test/synthetic only")
    if '#[cfg(any(test, feature = "synthetic-test-bin"))]\npub struct RuntimeSessionOrchestrator' not in sources.get("runtime", ""):
        failures.append("retired managed runtime orchestrator must remain test/synthetic only")

    return failures


def read(root: Path) -> dict[str, str]:
    sources = {key: (root / path).read_text(encoding="utf-8") for key, path in SOURCES.items()}
    sources["runtime"] = (root / "apps/profile-bridge/src/runtime_bundle.rs").read_text(encoding="utf-8")
    return sources


def self_test(sources: dict[str, str]) -> list[str]:
    failures: list[str] = []
    mutations = (
        ("local", "mark_local_unsynced(workspace.path())", "mark_removed();",
         "durable local dirty evidence"),
        ("local", "Ok(current)\n}", "Err(LocalOpenError::StaleLocalWorkspace)\n}",
         "ordinary local Open must not depend on cloud version projection"),
        ("local", "BridgeWorkspaceLock::acquire_or_recover_interrupted(&workspace",
         "BridgeWorkspaceLock::acquire(&workspace",
         "native Open must hold the existing per-profile OS admission through the shared recovery owner"),
        ("locks", "Self::acquire(workspace, device_id, epoch)", "Ok(())",
         "native Open must hold the existing per-profile OS admission through the shared recovery owner"),
        ("locks", "Self::recover_interrupted_launch(workspace, device_id, epoch)", "Ok(())",
         "native Open must hold the existing per-profile OS admission through the shared recovery owner"),
        ("local", "current.path() != observed.path()", "false",
         "local Open must re-read the same physical workspace under admission"),
        ("shipping", "drop(sync_owner);", "finish_cleanup(); drop(sync_owner);",
         "native closed Sync and Open must share the same Sync implementation"),
        ("shipping", "drop(operation);", "finish_cleanup(); drop(operation);",
         "native cleanup must follow owner release"),
        ("shipping", "try_admit_retirement_after_confirmed_save(", "skip_proof(",
         "native cleanup must follow owner release"),
        ("shipping", "wait_for_native_writer_release(", "unsafe_file_assumption(",
         "native file-release proof"),
        ("shipping", "ClosedSyncAdmission::try_acquire(&initial)", "no_sync_owner()",
         "one whole-operation per-profile OS Sync owner"),
        ("shipping", "if native_close_admits_automatic_sync(&open_result)", "if true",
         "normal native Open must sync only after verified Close"),
        ("local", "    let result = open_under_profile_admission(",
         "    let _operation = ClosedSyncAdmission::try_acquire(&workspace);\n    let result = open_under_profile_admission(",
         "native Open must not inherit cloud Sync admission"),
        ("shipping", "attempt >= MAX_CLOSED_SYNC_ATTEMPTS", "false",
         "closed Sync must stop after bounded retries"),
        ("shipping", "owner.stop_for_reconnect()", "drop(owner)",
         "reconnect must retain the original closed admission"),
        ("shipping", "owner.reconcile_closed_lease(&effective)", "Ok(())",
         "reconnect must retain the original closed admission"),
        ("shipping", "reconciled?;", "let _ = reconciled;",
         "reconnect must retain the original closed admission"),
        ("shipping", "                        operation,\n                        previously_confirmed,",
         "                        another_owner,\n                        previously_confirmed,",
         "reconnect must retain the original closed admission"),
        ("shipping",
         "confirmed_successor_profile_version(\n                workspace.profile_version(),\n                expected_base_version,\n            )?",
         "intent.expected_version.checked_add(1).ok_or(())?",
         "READY exact-successor recovery must use the D1 predecessor version before the CRM projection gate"),
        ("native", 'self.context.on("close"', 'self.context.on("missing"',
         "official native SDK/Playwright integration"),
        ("adapter", "return asyncio.run(run_local_profile(Path(sys.argv[2]), config, first_run))",
         "return run_ipc()", "user-native adapter"),
        ("operator", '#[cfg(any(test, feature = "synthetic-test-bin"))]\npub struct ProfileBridgeOperator',
         "pub struct ProfileBridgeOperator", "retired operator"),
    )
    for owner, before, after, expected in mutations:
        if before not in sources[owner]:
            failures.append(f"native ownership negative-fixture source missing: {owner} / {before}")
            continue
        modified = dict(sources)
        modified[owner] = modified[owner].replace(before, after)
        if not any(expected in failure for failure in check_sources(modified)):
            failures.append(f"native ownership negative fixture unexpectedly passed: {expected}")
    # A missing streamed Restore handoff or a missing verified tempfile GET is
    # rejected even if the sole materializer still holds its native lock.
    for before, after in (
        ("materialize_streamed_authoritative_generation(",
         "disconnected_streamed_materialization("),
        (".download_generation_object_to_temporary_file(",
         ".download_generation_object("),
    ):
        entry = function_body(sources["authoritative"], "fn ensure_authoritative_generation_to<")
        if before not in entry:
            failures.append(f"streamed Restore negative fixture source missing: {before}")
            continue
        modified = dict(sources)
        modified["authoritative"] = sources["authoritative"].replace(
            entry, entry.replace(before, after, 1), 1
        )
        if not any(
            "confirmed-current DRAFT/READY reconciliation must use the shared Bridge recovery owner"
            in failure for failure in check_sources(modified)
        ):
            failures.append(f"missing streamed Restore handoff unexpectedly accepted: {before}")
    for owner, marker, expected in (
        ("generation", "pub fn sync_closed_local_draft<",
         "closed DRAFT Sync must use the shared same-device Bridge recovery owner"),
        ("shipping", "fn sync_closed_ready_with_rebase(",
         "closed READY Sync must use the shared same-device Bridge recovery owner"),
        ("shipping", "fn reconcile_pending_current(",
         "closed READY Sync must use the shared same-device Bridge recovery owner"),
        ("shipping", "fn publish_prepared_ready_snapshot(",
         "closed READY Sync must use the shared same-device Bridge recovery owner"),
        ("shipping", "fn rebase_local_current_after_exact_successor(",
         "same-device successor rebase must change only the marker under the native writer gate"),
        ("authoritative", "fn materialize_streamed_authoritative_generation<",
         "confirmed-current DRAFT/READY reconciliation must use the shared Bridge recovery owner"),
    ):
        failures.extend(mutation_guard_coverage(sources, owner, marker, expected))

    # The split pending recovery must remain connected to READY Sync, reject
    # non-exact descriptors before acquiring the writer and recheck the marker.
    for marker, before, after in (
        ("fn sync_closed_ready_with_rebase(", "reconcile_pending_current(",
         "disconnected_pending_recovery("),
        ("fn reconcile_pending_current(", "if !pending_descriptor_matches_current(pending, current)",
         "if false"),
        ("fn reconcile_pending_current(", "unmatched_pending_is_terminal_conflict(",
         "ignore_pending_conflict("),
        ("fn reconcile_pending_current(", "return Err(ClosedReadySyncError::VersionConflict)",
         "return Ok(None)"),
        ("fn reconcile_pending_current(", "return Ok(None)", "continue_recovery()"),
        ("fn reconcile_pending_current(", "if active.pending_sync() != Some(pending)", "if false"),
    ):
        body = function_body(sources["shipping"], marker)
        if before not in body:
            failures.append(f"pending recovery negative fixture missing: {marker}/{before}")
            continue
        changed = dict(sources)
        changed["shipping"] = sources["shipping"].replace(
            body, body.replace(before, after, 1), 1
        )
        if not any(
            "closed READY Sync must use the shared same-device Bridge recovery owner" in failure
            for failure in check_sources(changed)
        ):
            failures.append(f"pending recovery negative fixture unexpectedly accepted: {marker}/{before}")

    # Removing one native-file gate must not be masked by another guarded phase.
    for owner, marker, omitted, expected in (
        ("generation", "pub fn sync_closed_local_draft<",
         "browser_writer_locks_absent(&workspace)",
         "closed DRAFT Sync must use the shared same-device Bridge recovery owner"),
        ("shipping", "fn sync_closed_ready_with_rebase(",
         "browser_writer_locks_absent(&workspace)",
         "closed READY Sync must use the shared same-device Bridge recovery owner"),
        ("shipping", "fn publish_prepared_ready_snapshot(",
         "browser_writer_locks_absent(&active)",
         "closed READY Sync must use the shared same-device Bridge recovery owner"),
        ("shipping", "fn rebase_local_current_after_exact_successor(",
         "browser_writer_locks_absent(&active)",
         "same-device successor rebase must change only the marker under the native writer gate"),
        ("generation", "pub(crate) fn finish_pending_sync_under_writer(",
         "browser_writer_locks_absent(workspace)",
         "exact committed Sync finalizer lost its native/marker gate"),
    ):
        body = function_body(sources[owner], marker)
        if omitted not in body:
            failures.append(f"native-gate negative fixture missing: {owner}/{marker}")
            continue
        changed = dict(sources)
        changed[owner] = sources[owner].replace(body, body.replace(omitted, "native_gate_skipped"), 1)
        if not any(expected in failure for failure in check_sources(changed)):
            failures.append(f"missing native gate unexpectedly accepted: {owner}/{marker}")

    return failures


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path("."))
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    root = args.root.resolve()
    try:
        sources = read(root)
    except OSError as error:
        print(f"ERROR: native ProfileBridge ownership sources unavailable: {error}")
        return 1
    failures = self_test(sources) if args.self_test else check_sources(sources)
    if failures:
        for failure in failures:
            print(f"ERROR: {failure}")
        return 1
    print("Phase 2F native single-owner boundary and negative fixtures passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
