#!/usr/bin/env python3
"""Permanent policy checks for the profile-generation R2/TLS/SHA-256 boundary."""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

CRATE = Path("crates/encrypted-generation-domain")

REQUIRED_FRAGMENTS = (
    'b"BPGC0002"',
    "Sha256::new()",
    "PlaintextDigest(plain_hash.finalize().into())",
    "EncryptedGenerationError::DigestMismatch",
    "if source.read(&mut trailing)? != 0",
    "MAX_STREAM_CONTAINER_BYTES",
    "open_generation_streaming",
    "put_immutable",
    "commit_current",
    "rollback",
    "plan_orphans",
    "render_metadata_only",
    "zeroize",
    "Zeroizing",
    "let mut plaintext = Zeroizing::new(Vec::new())",
    "changed_payload_length_trailing_bytes_and_legacy_aead_fail_closed",
)

FORBIDDEN_FRAGMENTS = (
    "temp/browser_profiles",
    "temp\\browser_profiles",
    "rand::",
    "getrandom::",
    "println!",
    "eprintln!",
    "dbg!",
    "XChaCha20Poly1305",
    "GenerationDek",
    "NonceDomain",
    "NoncePrefix",
    "key_derivation",
    "chacha20poly1305",
)

SENSITIVE_DEBUG = re.compile(
    r"#\[derive\([^\]]*Debug[^\]]*\)\]\s*(?:pub(?:\(crate\))?\s+)?struct\s+"
    r"(?:OpenedGeneration|RestoreResult)",
    re.MULTILINE,
)


def check(root: Path) -> list[str]:
    failures: list[str] = []
    crate = root / CRATE
    sources = sorted((crate / "src").glob("*.rs"))
    if not sources:
        return [f"missing encrypted generation sources below {crate / 'src'}"]
    source_text = "\n".join(path.read_text(encoding="utf-8") for path in sources)

    for fragment in REQUIRED_FRAGMENTS:
        if fragment not in source_text:
            failures.append(f"missing required Step 9 boundary: {fragment}")
    for fragment in FORBIDDEN_FRAGMENTS:
        if fragment in source_text:
            failures.append(f"forbidden Step 9 source fragment: {fragment}")
    if SENSITIVE_DEBUG.search(source_text):
        failures.append("plaintext-bearing types must not derive Debug")

    workspace = root / "Cargo.toml"
    if not workspace.is_file():
        failures.append("missing workspace Cargo.toml")
    else:
        workspace_text = workspace.read_text(encoding="utf-8")
        exact_pins = (
            'sha2 = { version = "=0.11.0"',
            'zeroize = { version = "=1.9.0"',
        )
        for pin in exact_pins:
            if pin not in workspace_text:
                failures.append(f"missing exact integrity dependency pin: {pin}")

    bootstrap_workflows = sorted((root / ".github/workflows").glob("step9-*.yml"))
    if bootstrap_workflows:
        failures.append("temporary Step 9 workflows must be removed")

    return failures


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path.cwd())
    args = parser.parse_args()

    failures = check(args.root.resolve())
    if failures:
        for failure in failures:
            print(f"ERROR: {failure}", file=sys.stderr)
        return 1
    print("Profile generation R2/TLS/SHA-256 integrity policy passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
