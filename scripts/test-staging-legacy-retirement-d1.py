#!/usr/bin/env python3
"""Synthetic staging legacy retention admission through the sole D1 journal.

No provider credentials, URLs, R2 mutation or production data are used.
0042's native cold-Restore proof remains separate and independently tested.
"""

import runpy
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NATIVE = runpy.run_path(str(ROOT / "scripts/test-profile-current-cold-retirement-d1.py"))
FX = NATIVE["FX"]
MIGRATION = ROOT / "migrations/d1-successor-v2/0046_staging_legacy_generation_retirement.sql"
PREDECESSORS = (
    ROOT / "migrations/d1-successor-v2/0044_profile_delete_exact_upload_expiry.sql",
    ROOT / "migrations/d1-successor-v2/0045_profile_display_name.sql",
)
OLDER = "generation_historical_001"
NO_NATIVE_PROOF = "0" * 64


def setup() -> sqlite3.Connection:
    db = NATIVE["setup"]()
    for predecessor in PREDECESSORS:
        db.executescript(predecessor.read_text(encoding="utf-8"))
    db.executescript(MIGRATION.read_text(encoding="utf-8"))
    FX["owner_register"](db, OLDER, 260)
    FX["owner_verify"](db, OLDER, 270)
    db.execute(
        "INSERT INTO device_authorizations "
        "(tenant_id,device_id,profile_id,generation_id,version,status,"
        "evidence_reference,authorized_by_actor_id,updated_by_actor_id,"
        "authorized_at_ms,updated_at_ms,revoked_at_ms) "
        "VALUES (?,?,?,?,1,'ACTIVE','historical_test_device',?,?,280,280,NULL)",
        (FX["TENANT"], FX["DEVICE"], FX["PROFILE"], OLDER, FX["OWNER"], FX["OWNER"]),
    )
    db.commit()
    return db


def legacy(**overrides: object) -> dict[str, object]:
    data = NATIVE["intent"](
        generation_id=OLDER,
        object_key=FX["canonical_key"](OLDER),
        sealed_current_native_sha256=NO_NATIVE_PROOF,
        restored_current_native_sha256=NO_NATIVE_PROOF,
    )
    data["admission_provenance"] = "STAGING_LEGACY_NO_NATIVE_RESTORE"
    data.update(overrides)
    return data


def admit(db: sqlite3.Connection, **overrides: object) -> None:
    data = legacy(**overrides)
    fields = list(data)
    db.execute(
        "INSERT INTO profile_generation_retirement_intents ("
        + ",".join(fields) + ") VALUES (" + ",".join("?" for _ in fields) + ")",
        tuple(data[field] for field in fields),
    )


def denied(db: sqlite3.Connection, **changes: object) -> None:
    db.execute("SAVEPOINT staging_legacy_negative")
    try:
        admit(db, **changes)
    except sqlite3.IntegrityError:
        db.execute("ROLLBACK TO staging_legacy_negative")
        db.execute("RELEASE staging_legacy_negative")
    else:
        db.execute("ROLLBACK TO staging_legacy_negative")
        db.execute("RELEASE staging_legacy_negative")
        raise AssertionError(f"unsafe legacy retirement admitted: {changes}")


def test_staging_legacy_admission() -> None:
    db = setup()
    try:
        # Canonical native proof is never inferred from a verified old object.
        denied(db, admission_provenance="NATIVE_COLD_CURRENT")
        denied(db, restored_current_native_sha256="f" * 64)
        denied(db, sealed_current_native_sha256="f" * 64)
        denied(db, admission_provenance="UNKNOWN")
        denied(db, generation_id=FX["CANDIDATE"],
               object_key=FX["canonical_key"](FX["CANDIDATE"]))
        denied(db, expected_profile_version=2)
        denied(db, observed_current_generation_id=OLDER)
        denied(db, metadata_digest="c" * 64)
        denied(db, container_digest="c" * 64)
        denied(db, current_metadata_digest="c" * 64)
        denied(db, admitted_by_device_id="device_unauthorized_test")
        denied(db, admitted_by_actor_id="actor_unauthorized_test")
        denied(db, not_before_at_ms=360499)

        # The actor's *same* bound device needs a currently usable copy.
        db.execute(
            "UPDATE device_authorizations SET status='REVOKED',revoked_at_ms=350,updated_at_ms=350 "
            "WHERE profile_id=? AND generation_id=?", (FX["PROFILE"], FX["CANDIDATE"]),
        )
        denied(db)
        db.execute(
            "UPDATE device_authorizations SET status='ACTIVE',revoked_at_ms=NULL,updated_at_ms=351 "
            "WHERE profile_id=? AND generation_id=?", (FX["PROFILE"], FX["CANDIDATE"]),
        )
        db.execute(
            "UPDATE device_authorizations SET status='REVOKED',revoked_at_ms=350,updated_at_ms=350 "
            "WHERE profile_id=? AND generation_id=?", (FX["PROFILE"], OLDER),
        )
        denied(db)
        db.execute(
            "UPDATE device_authorizations SET status='ACTIVE',revoked_at_ms=NULL,updated_at_ms=351 "
            "WHERE profile_id=? AND generation_id=?", (FX["PROFILE"], OLDER),
        )

        db.execute(
            "UPDATE profile_coordinator_projections SET coordinator_status='active',"
            "active_session_id=?,active_device_id=?,active_epoch=1,"
            "idle_expires_at_ms=1000,hard_expires_at_ms=2000 "
            "WHERE tenant_id=? AND profile_id=?",
            (FX["SESSION"], FX["DEVICE"], FX["TENANT"], FX["PROFILE"]),
        )
        denied(db)
        db.execute(
            "UPDATE profile_coordinator_projections SET coordinator_status='idle',"
            "active_session_id=NULL,active_device_id=NULL,active_epoch=NULL,"
            "idle_expires_at_ms=NULL,hard_expires_at_ms=NULL "
            "WHERE tenant_id=? AND profile_id=?",
            (FX["TENANT"], FX["PROFILE"]),
        )

        db.execute(
            "INSERT INTO device_authorizations "
            "(tenant_id,device_id,profile_id,generation_id,version,status,"
            "evidence_reference,authorized_by_actor_id,updated_by_actor_id,"
            "authorized_at_ms,updated_at_ms,revoked_at_ms) "
            "VALUES (?,?,?,?,1,'ACTIVE','foreign_device',?,?,280,280,NULL)",
            (FX["TENANT"], "device_foreign_test", FX["PROFILE"], OLDER,
             FX["OWNER"], FX["OWNER"]),
        )
        denied(db)
        db.execute(
            "DELETE FROM device_authorizations "
            "WHERE generation_id=? AND device_id='device_foreign_test'",
            (OLDER,),
        )
        admit(db)
        old_grant = db.execute(
            "SELECT status,revoked_at_ms FROM device_authorizations "
            "WHERE profile_id=? AND generation_id=? AND device_id=?",
            (FX["PROFILE"], OLDER, FX["DEVICE"]),
        ).fetchone()
        assert tuple(old_grant) == ("REVOKED", 500)
        current_grant = db.execute(
            "SELECT status FROM device_authorizations "
            "WHERE profile_id=? AND generation_id=? AND device_id=?",
            (FX["PROFILE"], FX["CANDIDATE"], FX["DEVICE"]),
        ).fetchone()
        assert current_grant["status"] == "ACTIVE"
        receipt = db.execute(
            "SELECT admission_provenance, sealed_current_native_sha256,deleted_at_ms "
            "FROM profile_generation_retirement_intents "
            "WHERE generation_id=?", (OLDER,),
        ).fetchone()
        assert receipt["admission_provenance"] == "STAGING_LEGACY_NO_NATIVE_RESTORE"
        assert receipt["sealed_current_native_sha256"] == NO_NATIVE_PROOF
        assert receipt["deleted_at_ms"] is None
        denied(db)
        try:
            db.execute(
                "UPDATE profile_generation_retirement_intents "
                "SET admission_provenance='NATIVE_COLD_CURRENT' "
                "WHERE generation_id=?", (OLDER,),
            )
        except sqlite3.IntegrityError:
            pass
        else:
            raise AssertionError("legacy provenance could be rewritten")
        try:
            db.execute(
                "UPDATE device_authorizations SET status='ACTIVE', revoked_at_ms=NULL "
                "WHERE profile_id=? AND generation_id=?", (FX["PROFILE"], OLDER),
            )
        except sqlite3.IntegrityError:
            pass
        else:
            raise AssertionError("retired old generation could be re-granted")
        db.execute(
            "UPDATE profile_generation_retirement_intents SET deleted_at_ms=360500 "
            "WHERE generation_id=?", (OLDER,),
        )
        assert db.execute(
            "SELECT deleted_at_ms FROM profile_generation_retirement_intents "
            "WHERE generation_id=?", (OLDER,),
        ).fetchone()[0] == 360500
        assert db.execute("PRAGMA foreign_key_check").fetchall() == []
    finally:
        db.close()


def test_native_cold_current_still_works_after_additive_migration() -> None:
    db = setup()
    try:
        NATIVE["admit"](db)
        row = db.execute(
            "SELECT admission_provenance,sealed_current_native_sha256 "
            "FROM profile_generation_retirement_intents WHERE generation_id=?",
            (FX["BASE"],),
        ).fetchone()
        assert tuple(row) == ("NATIVE_COLD_CURRENT", "f" * 64)
        assert db.execute(
            "SELECT status FROM device_authorizations WHERE profile_id=? "
            "AND generation_id=?", (FX["PROFILE"], FX["BASE"]),
        ).fetchone()[0] == "REVOKED"
        assert db.execute("PRAGMA foreign_key_check").fetchall() == []
    finally:
        db.close()


def test_existing_terminal_receipt_survives_schema_upgrade() -> None:
    db = NATIVE["setup"]()
    try:
        NATIVE["admit"](db)
        db.execute(
            "UPDATE profile_generation_retirement_intents SET deleted_at_ms=360500"
        )
        db.commit()
        for predecessor in PREDECESSORS:
            db.executescript(predecessor.read_text(encoding="utf-8"))
        db.executescript(MIGRATION.read_text(encoding="utf-8"))
        assert tuple(db.execute(
            "SELECT admission_provenance,deleted_at_ms "
            "FROM profile_generation_retirement_intents"
        ).fetchone()) == ("NATIVE_COLD_CURRENT", 360500)
        assert db.execute("PRAGMA foreign_key_check").fetchall() == []
    finally:
        db.close()


def test_signed_old_put_expiry_is_an_admission_fence() -> None:
    # The signed capability must be recorded WHILE the earlier generation is
    # still writable; schema0044 correctly forbids issuing a new one later.
    db = NATIVE["setup"](extra_signed_put=True)
    try:
        for predecessor in PREDECESSORS:
            db.executescript(predecessor.read_text(encoding="utf-8"))
        db.executescript(MIGRATION.read_text(encoding="utf-8"))
        old = {
            "generation_id": FX["BASE"],
            "object_key": FX["canonical_key"](FX["BASE"]),
        }
        denied(db, not_before_at_ms=360400, **old)
        admit(db, not_before_at_ms=360500, **old)
        assert db.execute(
            "SELECT not_before_at_ms FROM profile_generation_retirement_intents "
            "WHERE generation_id=?", (FX["BASE"],),
        ).fetchone()[0] == 360500
    finally:
        db.close()


def main() -> int:
    test_staging_legacy_admission()
    test_native_cold_current_still_works_after_additive_migration()
    test_existing_terminal_receipt_survives_schema_upgrade()
    test_signed_old_put_expiry_is_an_admission_fence()
    print("Staging legacy D1 exact-key retirement: native proof separation, "
          "owner/device/CURRENT fencing, old-grant revoke, one-way receipt PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
