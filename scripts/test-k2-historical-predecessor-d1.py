#!/usr/bin/env python3
"""Read-only D1 proof: eligible VERIFIED ancestors of exact CURRENT only.

The descriptor is not a native cold-restore proof or an R2 deletion permission.
The D1 retirement admission remains independently guarded.
"""

from __future__ import annotations

import re
import runpy
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ADAPTER = ROOT / "crates/cloudflare-adapters/src/d1_profile_generation_successor.rs"
FIXTURE = ROOT / "scripts/test-device-generation-commit-d1.py"


def retirement_query() -> str:
    # Execute the actual production D1 adapter query, not a separately
    # paraphrased SQL test. The fixture's D1 mutations are governed by the
    # canonical migrations and existing trigger-owned successor command.
    source = ADAPTER.read_text(encoding="utf-8")
    match = re.search(
        r'const LOAD_VERIFIED_RETIREMENT_ANCESTORS: &str = r#"(.*?)"#;',
        source,
        flags=re.DOTALL,
    )
    if match is None:
        raise AssertionError("canonical D1 historical candidate reader is missing")
    return match.group(1)


def main() -> int:
    fixture = runpy.run_path(str(FIXTURE))
    tenant = fixture["TENANT"]
    profile = fixture["PROFILE"]
    base = fixture["BASE"]
    current = fixture["CANDIDATE"]
    winner = fixture["WINNER"]
    query = retirement_query()
    connection = fixture["seed"]()
    try:
        # The production query reads retirement receipts as well as the immutable
        # successor journal. Execute it against the actual upgraded D1 schema.
        for revision in range(37, 48):
            matches = list((ROOT / "migrations/d1-successor-v2").glob(f"{revision:04d}_*.sql"))
            assert len(matches) == 1, (revision, matches)
            connection.executescript(matches[0].read_text(encoding="utf-8"))

        def find(target: str, *, tenant_id: str = tenant, device: str = fixture["DEVICE"]):
            return connection.execute(query, (tenant_id, profile, target, device, target)).fetchone()

        # A VERIFIED base without a committed N+1 does not invent an ancestor.
        assert find(base) is None
        fixture["insert_device_commit"](connection, fixture["command_values"]())
        connection.commit()
        row = find(current)
        assert row is not None
        assert row["generation_id"] == base
        assert row["object_key"] == fixture["canonical_key"](base)
        assert row["metadata_digest"] == "a" * 64
        assert row["container_digest"] == "b" * 64
        assert find(base) is None
        assert find(current, tenant_id="tenant_foreign_history") is None
        assert find(current, device="device_foreign_history") is None

        # Even a previously valid historical descriptor becomes ineligible
        # if CURRENT advances by an independent governed activation. Never
        # infer ancestry by age or cross an independent activation.
        fixture["owner_register"](connection, winner, 110)
        fixture["owner_verify"](connection, winner, 115)
        fixture["owner_activate"](connection, winner, 3, 120)
        connection.commit()
        assert find(current) is None
        assert find(winner) is None

        # The reader never grants WORKING, changes the pointer or deletes R2.
        assert connection.execute(
            "SELECT COUNT(*) FROM profile_generation_successor_commands"
        ).fetchone()[0] == 1
        print("K2 D1 exact retirement ancestor query is read-only and fail-closed.")
    finally:
        connection.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
