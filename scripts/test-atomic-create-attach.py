#!/usr/bin/env python3
"""Exercise the real D1 command SQL as one atomic Create-and-attach batch.

This verifies the SQLite guards independently of the React and Worker layers.
It deliberately uses an in-memory database; no Cloudflare resource is modified.
"""

from __future__ import annotations

import re
import sqlite3
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
GOVERNED = ROOT / "crates/cloudflare-adapters/src/d1_governed_commands.rs"
TENANT = "tenant_atomic_profile"
OWNER = "owner_atomic_profile"
MEMBER = "member_atomic_profile"
NOW = 1000


def sql_constant(source: str, name: str) -> str:
    match = re.search(rf'const\s+{name}:\s*&str\s*=\s*r#"(.*?)"#;', source, re.DOTALL)
    assert match, f"missing governed SQL constant {name}"
    return match.group(1)


def database() -> sqlite3.Connection:
    db = sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys = ON")
    for path in sorted((ROOT / "migrations/d1").glob("[0-9][0-9][0-9][0-9]_*.sql")):
        # The current D1 successor lineage uses the expanded PAS2 fingerprint.
        source = (
            ROOT / "migrations/d1-successor/0027_pas2_payload_fingerprint_expand.sql"
            if path.name.startswith("0027_") else path
        )
        db.executescript(source.read_text(encoding="utf-8"))
    # The assignment guard in 0045 references the deletion lifecycle tables
    # introduced in 0041, so exercise the entire current successor schema.
    for path in sorted((ROOT / "migrations/d1-successor-v2").glob("[0-9][0-9][0-9][0-9]_*.sql")):
        db.executescript(path.read_text(encoding="utf-8"))
    db.execute(
        "INSERT INTO tenants VALUES (?, 'Atomic Test', 'ACTIVE', 1, ?, ?)",
        (TENANT, NOW, NOW),
    )
    for actor, role in ((OWNER, "TENANT_OWNER"), (MEMBER, "MEMBER")):
        identity = f"identity_{actor}"
        db.execute(
            "INSERT INTO identities(identity_id, access_subject, created_at_ms) VALUES (?, ?, ?)",
            (identity, f"{actor}@example.invalid", NOW),
        )
        db.execute(
            """INSERT INTO memberships (
                tenant_id, actor_id, identity_id, role, status, version, created_at_ms, updated_at_ms
            ) VALUES (?, ?, ?, ?, 'ACTIVE', 1, ?, ?)""",
            (TENANT, actor, identity, role, NOW, NOW),
        )
    for client, status in (
        ("client_active", "ACTIVE"),
        ("client_archived", "ARCHIVED"),
        ("client_merged", "MERGED"),
    ):
        db.execute(
            """INSERT INTO clients (
                tenant_id, client_id, kind, display_name, status, version,
                created_by_actor_id, updated_by_actor_id, created_at_ms, updated_at_ms
            ) VALUES (?, ?, 'PERSON', ?, ?, 1, ?, ?, ?, ?)""",
            (TENANT, client, client, status, OWNER, OWNER, NOW, NOW),
        )
    db.commit()
    return db


def batch(
    db: sqlite3.Connection,
    sql: dict[str, str],
    *,
    profile: str,
    client: str,
    actor: str = OWNER,
    collide_audit: bool = False,
) -> None:
    """Mirror one D1Database.batch statement order and its all-or-none effect."""
    command = f"command_{profile}"
    key = f"idem_{profile}"
    audit = f"audit_{profile}"
    outbox = f"outbox_{profile}"
    with db:
        db.execute(
            sql["PROFILE_CREATE_COMMAND"],
            (TENANT, command, actor, profile, "Atomic Profile", NOW),
        )
        db.execute(
            sql["PROFILE_CREATOR_GRANT"],
            (TENANT, actor, profile, "PROFILE_OPERATOR", actor, "profile creator access", NOW),
        )
        db.execute(
            sql["PROFILE_ASSIGNMENT_COMMAND"],
            (
                TENANT, command, actor, f"assignment_{profile}",
                profile, client, "ASSIGN", 1, "Created from the client card", NOW,
            ),
        )
        db.execute(
            sql["IDEMPOTENCY_CREATE"],
            (TENANT, actor, key, "profile.create", "a" * 64, "created", profile, NOW, NOW + 1000),
        )
        if collide_audit:
            db.execute(
                """INSERT INTO audit_events (
                    tenant_id, audit_event_id, correlation_id, actor_id, action,
                    resource_type, resource_id, result_code, occurred_at_ms
                ) VALUES (?, ?, 'collision', ?, 'fixture', 'profile', ?, 'fixture', ?)""",
                (TENANT, audit, actor, profile, NOW),
            )
        db.execute(
            sql["AUDIT_CREATE"],
            (TENANT, audit, "correlation_atomic", actor, "profile.create", "profile", profile, "created", NOW),
        )
        db.execute(
            sql["OUTBOX_CREATE"],
            (TENANT, outbox, "profile_metadata", profile, 2, "profile.created_and_assigned.v1", "{}", NOW),
        )


def assert_absent(db: sqlite3.Connection, profile: str) -> None:
    checks = (
        ("profile_create_commands", "profile_id", profile),
        ("browser_profiles", "profile_id", profile),
        ("profile_grants", "profile_id", profile),
        ("profile_assignment_commands", "profile_id", profile),
        ("profile_client_assignments", "profile_id", profile),
        ("idempotency_records", "idempotency_key", f"idem_{profile}"),
        ("audit_events", "audit_event_id", f"audit_{profile}"),
        ("outbox_events", "outbox_event_id", f"outbox_{profile}"),
    )
    for table, field, value in checks:
        count = db.execute(
            f"SELECT COUNT(*) FROM {table} WHERE tenant_id = ? AND {field} = ?",
            (TENANT, value),
        ).fetchone()[0]
        assert count == 0, f"partial state in {table} for {profile}"


def main() -> None:
    source = GOVERNED.read_text(encoding="utf-8")
    assert "pub async fn create_and_attach_profile(" in source
    assert "create_profile_transaction(" in source
    assert '"profile.created_and_assigned.v1"' in source
    sql = {
        name: sql_constant(source, name)
        for name in (
            "PROFILE_CREATE_COMMAND",
            "PROFILE_CREATOR_GRANT",
            "PROFILE_ASSIGNMENT_COMMAND",
            "IDEMPOTENCY_CREATE",
            "AUDIT_CREATE",
            "OUTBOX_CREATE",
        )
    }
    db = database()

    batch(db, sql, profile="profile_good", client="client_active")
    assert db.execute(
        "SELECT status, version, metadata_version FROM browser_profiles WHERE profile_id = 'profile_good'"
    ).fetchone() == ("DRAFT", 1, 2)
    assert db.execute(
        "SELECT client_id FROM profile_client_assignments WHERE profile_id = 'profile_good' AND closed_at_ms IS NULL"
    ).fetchone() == ("client_active",)
    assert db.execute(
        "SELECT aggregate_type, aggregate_version, event_type FROM outbox_events WHERE aggregate_id = 'profile_good'"
    ).fetchall() == [("profile_metadata", 2, "profile.created_and_assigned.v1")]
    assert db.execute(
        "SELECT COUNT(*) FROM idempotency_records WHERE idempotency_key = 'idem_profile_good'"
    ).fetchone()[0] == 1

    for profile, client, actor, expected in (
        ("profile_archived", "client_archived", OWNER, "profile_assignment_client_not_active"),
        ("profile_merged", "client_merged", OWNER, "profile_assignment_client_not_active"),
        ("profile_missing", "client_missing", OWNER, "profile_assignment_client_not_active"),
        ("profile_not_owner", "client_active", MEMBER, "profile_assignment_owner_required"),
    ):
        try:
            batch(db, sql, profile=profile, client=client, actor=actor)
        except sqlite3.IntegrityError as exc:
            assert expected in str(exc), (profile, str(exc))
        else:
            raise AssertionError(f"invalid Create-and-attach succeeded: {profile}")
        assert_absent(db, profile)

    try:
        batch(db, sql, profile="profile_late_failure", client="client_active", collide_audit=True)
    except sqlite3.IntegrityError as exc:
        assert "UNIQUE constraint failed" in str(exc)
    else:
        raise AssertionError("late audit failure unexpectedly committed")
    assert_absent(db, "profile_late_failure")
    db.close()
    print("Atomic Profile Create-and-attach D1 success and rollback invariants passed.")


if __name__ == "__main__":
    main()
