#![cfg(feature = "synthetic-test-bin")]

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_root(label: &str) -> std::path::PathBuf {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "profile-bridge-synthetic-{label}-{}-{counter}",
        std::process::id()
    ))
}

#[test]
fn synthetic_operator_cli_commits_dirty_generation() -> Result<(), Box<dyn std::error::Error>> {
    let root = temp_root("success");
    if root.exists() {
        fs::remove_dir_all(&root)?;
    }
    let output = Command::new(env!("CARGO_BIN_EXE_profile-bridge-synthetic"))
        .arg("profilebridge://claim/claim_0123456789abcdef0123456789abcdef")
        .arg(&root)
        .output()?;

    let _ = fs::remove_dir_all(&root);
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout)?,
        "synthetic-operator-complete state=DIRTY_LOCAL_COMMITTED_GENERATION\n"
    );
    #[cfg(not(windows))]
    assert!(output.stderr.is_empty());
    #[cfg(windows)]
    {
        // The Windows operator emits timings even on success. Accept only
        // these named phases and a numeric duration, never arbitrary stderr.
        let expected = [
            "bridge_open_phase name=runtime_integrity",
            "bridge_open_subphase name=device_key",
            "bridge_open_subphase name=device_authentication",
            "bridge_open_subphase name=enrollment_claim",
            "bridge_open_subphase name=coordinator_claim",
            "bridge_open_phase name=authenticated_claim",
            "bridge_open_phase name=authoritative_materialization",
            "bridge_open_subphase name=browser_preflight",
            "bridge_open_subphase name=workspace_metadata",
            "bridge_open_phase name=native_admission",
            "bridge_open_phase name=managed_browser_launch",
            "bridge_save_subphase name=native_clone_and_integrity",
            "bridge_save_subphase name=snapshot_and_verify",
            "bridge_save_subphase name=write_admission_request",
            "bridge_save_subphase name=seal_and_digest",
        ];
        let stderr = std::str::from_utf8(&output.stderr)?;
        assert_eq!(stderr.lines().count(), expected.len());
        for (line, phase) in stderr.lines().zip(expected) {
            let (name, elapsed) = line.split_once(" elapsed_ms=").ok_or("missing duration")?;
            assert!(name == phase && elapsed.parse::<u128>().is_ok());
        }
    }
    Ok(())
}

#[test]
fn synthetic_operator_cli_rejects_invalid_claim_without_echoing_it()
-> Result<(), Box<dyn std::error::Error>> {
    let root = temp_root("invalid");
    let secret_like_claim = "profilebridge://claim/not-valid/secret-claim";
    let output = Command::new(env!("CARGO_BIN_EXE_profile-bridge-synthetic"))
        .arg(secret_like_claim)
        .arg(&root)
        .output()?;

    let _ = fs::remove_dir_all(&root);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr)?;
    assert!(stderr.contains("invalid claim URI"));
    assert!(!stderr.contains(secret_like_claim));
    Ok(())
}

#[test]
fn synthetic_operator_cli_rejects_relative_materialization_root()
-> Result<(), Box<dyn std::error::Error>> {
    let output = Command::new(env!("CARGO_BIN_EXE_profile-bridge-synthetic"))
        .arg("profilebridge://claim/claim_0123456789abcdef0123456789abcdea")
        .arg("relative-root")
        .output()?;

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8(output.stderr)?.contains("materialization root must be absolute"));
    Ok(())
}
