#!/usr/bin/env python3
"""The native Firefox file-lock owner is Rust/ProfileBridge, not Camouhost."""

from __future__ import annotations

import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BROWSER_EXECUTION = ROOT / "apps/profile-bridge/src/browser_execution.rs"
LOCAL_OPEN = ROOT / "apps/profile-bridge/src/local_browser_open.rs"
GENERATION_INIT = ROOT / "apps/profile-bridge/src/generation_initialization.rs"
SHIPPING = ROOT / "apps/profile-bridge/src/shipping_composition.rs"
CLI = ROOT / "apps/profile-bridge/src/main.rs"
REAL_RUNTIME = ROOT / "runtime/camouhost/real.py"
NATIVE_PROCESS = ROOT / "runtime/camouhost/native_process.py"


def source(path: Path) -> str:
    return path.read_text(encoding="utf-8")


class RustFirefoxWriterLockOwnershipTests(unittest.TestCase):
    def test_rust_owns_real_native_lock_probe_and_os_regressions(self) -> None:
        browser = source(BROWSER_EXECUTION)
        self.assertIn("browser_writer_locks_absent_at", browser)
        self.assertIn("observed_browser_writer_locks_at", browser)
        self.assertIn("windows_parent_lock_requires_live_exclusive_file_handle_to_block", browser)
        self.assertIn("unix_unknown_firefox_marker_never_authorizes_clean_release", browser)
        self.assertIn("browser_lock_is_never_deleted_and_requires_recovery", browser)

    def test_local_open_checks_native_file_access_before_and_after_camouhost(self) -> None:
        opened = source(LOCAL_OPEN)
        self.assertNotIn('"--materialize-identity"', opened)
        admission = opened.split("fn open_under_profile_admission(", 1)[1].split("#[cfg(test)]", 1)[0]
        before, after = admission.split('"--local-open"', 1)
        self.assertLess(
            before.index("browser_writer_locks_absent(&workspace)"),
            before.index("mark_local_unsynced(workspace.path())"),
        )
        self.assertIn("browser_writer_locks_absent(&workspace)", after)
        self.assertIn("if !native_released {", after)
        self.assertIn("return Err(LocalOpenError::BrowserNotClosedCleanly)", after)
        self.assertIn("crate::close_witness::verify_final_close(", opened)

    def test_existing_sync_rechecks_native_file_access_before_snapshot(self) -> None:
        initialized = source(GENERATION_INIT)
        shipping = source(SHIPPING)
        self.assertIn("browser_writer_locks_absent", initialized)
        cli = source(CLI)
        self.assertIn('"--sync-closed"', cli)
        self.assertIn("run_closed_profile_sync(&intent)", cli)
        self.assertNotIn("start_sync_after_close(", shipping)
        initial = shipping.split("fn run_initial_attempt(", 1)[1].split("pub fn run_delivery_command(", 1)[0]
        self.assertLess(
            initial.index("if native_close_admits_automatic_sync(&open_result)"),
            initial.index("run_closed_sync_with_admission("),
        )
        self.assertIn("result.map_err(ShippingCompositionError::LocalOpen)?", initial)
        self.assertIn("only_proven_native_close_enters_automatic_cloud_sync", shipping)
        self.assertIn("BRIDGE_SYNC_WAITING_FOR_NATIVE_FILE_RELEASE", shipping)
        closed = shipping.split("fn run_closed_sync_with_admission(", 1)[1]
        release = closed.index("wait_for_native_writer_release(")
        snapshot = closed.index("sync_after_native_close(")
        self.assertIn("browser_writer_locks_absent(&workspace)", closed[release:snapshot])
        self.assertIn("delay_seconds.saturating_mul(2).min(15)", shipping)
        self.assertIn("native_writer_wait_tests", shipping)
        self.assertIn("run_closed_sync(intent)", shipping)

    def test_camouhost_contains_no_native_file_lock_or_process_window_observer(self) -> None:
        for path in (REAL_RUNTIME, NATIVE_PROCESS):
            text = source(path)
            for forbidden in (
                "firefox_writer_active",
                "wait_for_browser_quiescence",
                "WindowsBrowserExitWitness",
                "EnumWindows",
                "CreateToolhelp32Snapshot",
                "WM_CLOSE",
                "PostMessage",
            ):
                with self.subTest(path=path.name, forbidden=forbidden):
                    self.assertNotIn(forbidden, text)

    def test_official_playwright_close_event_is_the_only_runtime_signal(self) -> None:
        native = source(NATIVE_PROCESS)
        real = source(REAL_RUNTIME)
        self.assertIn('context.on("close"', native)
        self.assertIn("wait_for_browser_close", native)
        self.assertIn('context.on("close"', real)
        self.assertIn("context_close_observed", real)


if __name__ == "__main__":
    unittest.main(verbosity=2)
