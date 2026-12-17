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


def cleanup_candidates(db, *, device=FX["DEVICE"], tenant=FX["TENANT"],
                       owner=True, after="", actor=FX["OWNER"]):
    source = (ROOT / "crates/cloudflare-adapters/src/d1_profile_generation_successor/current_retirement.rs").read_text(
        encoding="utf-8"
    )
    query = source.split('const CLEANUP_CANDIDATES: &str = r#"', 1)[1].split('"#;', 1)[0]
    return [tuple(row) for row in db.execute(query, (device, tenant, after, int(owner), actor, 64))]


def test_cleanup_only_after_terminal_receipt() -> None:
    db = setup()
    try:
        # A delete freeze is not proof of terminal absence.
        db.execute(
            "INSERT INTO profile_delete_commands (tenant_id, profile_id, command_id, "
            "command_actor_id, expected_profile_version, requested_at_ms) "
            "VALUES (?,?, 'command_cleanup_catalog', ?, 3, 900)",
            (FX["TENANT"], FX["PROFILE"], FX["OWNER"]),
        )
        assert cleanup_candidates(db) == []
        db.execute(
            "INSERT INTO profile_delete_object_receipts "
            "(tenant_id,profile_id,generation_id,object_key,metadata_digest,container_digest,deleted_at_ms) "
            "SELECT tenant_id,profile_id,generation_id,object_key,metadata_digest,container_digest,361001 "
            "FROM profile_delete_objects WHERE profile_id=?", (FX["PROFILE"],),
        )
        db.execute(
            "INSERT INTO profile_delete_completion_commands "
            "(tenant_id,profile_id,command_actor_id,expected_profile_version,completed_at_ms) "
            "VALUES (?,?,?,4,361002)", (FX["TENANT"], FX["PROFILE"], FX["OWNER"]),
        )
        assert cleanup_candidates(db) == [(FX["PROFILE"], FX["CANDIDATE"], 3, 5)]
        assert cleanup_candidates(db, owner=False) == []
        assert cleanup_candidates(db, device="device_unknown") == []
        assert cleanup_candidates(db, tenant="tenant_other") == []
    finally:
        db.close()


def test_native_current_proof_retires_skipped_ancestor() -> None:
    db = setup()
    try:
        # Publish one more exact successor through the actual governed journal.
        newest = "generation_rapid_reopen_current"
        db.execute(
            "UPDATE profile_coordinator_projections SET coordinator_status='active',"
            "active_session_id=?,active_device_id=?,active_epoch=1,"
            "idle_expires_at_ms=1000,hard_expires_at_ms=2000 "
            "WHERE tenant_id=? AND profile_id=?",
            (FX["SESSION"], FX["DEVICE"], FX["TENANT"], FX["PROFILE"]),
        )
        db.execute(
            "INSERT INTO profile_generation_successor_commands "
            "(tenant_id,profile_id,base_generation_id,generation_id,command_actor_id,"
            "device_id,authority_kind,object_key,metadata_digest,container_digest,"
            "container_bytes,expected_profile_version,coordinator_session_id,"
            "coordinator_fencing_token_digest,coordinator_epoch,coordinator_version,"
            "coordinator_sequence,executed_at_ms) "
            "SELECT tenant_id,profile_id,generation_id,?,command_actor_id,device_id,"
            "'INTERACTIVE_LAUNCH',?,?,?,container_bytes,3,coordinator_session_id,"
            "coordinator_fencing_token_digest,coordinator_epoch,coordinator_version,"
            "coordinator_sequence,400 FROM profile_generation_successor_commands "
            "WHERE tenant_id=? AND profile_id=? AND generation_id=?",
            (newest, FX["canonical_key"](newest), "1" * 64, "2" * 64,
             FX["TENANT"], FX["PROFILE"], FX["CANDIDATE"]),
        )
        db.execute(
            "INSERT INTO device_authorizations "
            "(tenant_id,device_id,profile_id,generation_id,version,status,"
            "evidence_reference,authorized_by_actor_id,updated_by_actor_id,"
            "authorized_at_ms,updated_at_ms,revoked_at_ms) "
            "VALUES (?,?,?,?,1,'ACTIVE','rapid_reopen_current',?,?,450,450,NULL)",
            (FX["TENANT"], FX["DEVICE"], FX["PROFILE"], newest,
             FX["OWNER"], FX["OWNER"]),
        )
        db.execute(
            "UPDATE profile_coordinator_projections SET coordinator_status='idle',"
            "active_session_id=NULL,active_device_id=NULL,active_epoch=NULL,"
            "idle_expires_at_ms=NULL,hard_expires_at_ms=NULL,projected_at_ms=460 "
            "WHERE tenant_id=? AND profile_id=?",
            (FX["TENANT"], FX["PROFILE"]),
        )
        current = dict(
            observed_current_generation_id=newest,
            expected_profile_version=4,
            current_object_key=FX["canonical_key"](newest),
            current_metadata_digest="1" * 64,
            current_container_digest="2" * 64,
        )
        assert tuple(db.execute(
            "SELECT status,version,active_generation_id FROM browser_profiles "
            "WHERE tenant_id=? AND profile_id=?",
            (FX["TENANT"], FX["PROFILE"]),
        ).fetchone()) == ("READY", 4, newest)
        NATIVE["denied"](db, **current)
        # 0046 admits only the immediate predecessor, leaving BASE stranded.
        NATIVE["admit"](
            db, **current, generation_id=FX["CANDIDATE"],
            object_key=FX["canonical_key"](FX["CANDIDATE"]),
            metadata_digest=FX["METADATA_DIGEST"], container_digest=FX["CONTAINER_DIGEST"],
        )
        db.execute("UPDATE profile_generation_retirement_intents SET deleted_at_ms=360500")
        db.commit()

        ancestor_migration = ROOT / "migrations/d1-successor-v2/0047_profile_retirement_ancestry.sql"
        db.executescript(ancestor_migration.read_text(encoding="utf-8"))
        # Exercise the actual Rust D1 selection SQL, not a second query fixture.
        rust = (ROOT / "crates/cloudflare-adapters/src/d1_profile_generation_successor.rs").read_text(
            encoding="utf-8"
        )
        query = rust.split('const LOAD_VERIFIED_RETIREMENT_ANCESTORS: &str = r#"', 1)[1].split('"#;', 1)[0]
        params = (FX["TENANT"], FX["PROFILE"], newest, FX["DEVICE"], newest)
        assert [row["generation_id"] for row in db.execute(query, params)] == [FX["BASE"]]
        # An interrupted proof is still discoverable after a later Save, even
        # when the immediate predecessor has already been removed.
        assert cleanup_candidates(db) == [(FX["PROFILE"], newest, 4, None)]
        assert cleanup_candidates(db, device="device_unknown") == []
        assert cleanup_candidates(db, tenant="tenant_other") == []
        assert cleanup_candidates(db, owner=False, actor="actor_unknown") == []
        assert cleanup_candidates(db, after=FX["PROFILE"]) == []

        # A verified unrelated generation is not an ancestor and cannot borrow
        # the native proof even if the same device holds its grant.
        NATIVE["denied"](
            db, **current, generation_id=OLDER, object_key=FX["canonical_key"](OLDER),
        )
        db.execute(
            "INSERT INTO device_authorizations "
            "(tenant_id,device_id,profile_id,generation_id,version,status,"
            "evidence_reference,authorized_by_actor_id,updated_by_actor_id,"
            "authorized_at_ms,updated_at_ms,revoked_at_ms) "
            "VALUES (?,?,?,?,1,'ACTIVE','other_device',?,?,470,470,NULL)",
            (FX["TENANT"], "device_other_ancestor_test", FX["PROFILE"], FX["BASE"],
             FX["OWNER"], FX["OWNER"]),
        )
        assert db.execute(query, params).fetchall() == []
        assert cleanup_candidates(db) == []
        NATIVE["denied"](db, **current)
        db.execute(
            "DELETE FROM device_authorizations WHERE generation_id=? AND device_id=?",
            (FX["BASE"], "device_other_ancestor_test"),
        )
        db.execute("SAVEPOINT pending_job")
        db.execute(
            "INSERT INTO device_jobs (tenant_id,job_id,device_id,profile_id,generation_id,"
            "aggregate_version,status,attempt,max_attempts,last_fence,updated_at_ms) "
            "VALUES (?,'job_cleanup_pending',?,?,?,1,'PENDING_DEVICE',0,3,0,480)",
            (FX["TENANT"], FX["DEVICE"], FX["PROFILE"], FX["BASE"]),
        )
        assert cleanup_candidates(db) == []
        assert db.execute(query, params).fetchall() == []
        db.execute("ROLLBACK TO pending_job")
        db.execute("RELEASE pending_job")
        assert cleanup_candidates(db) == [(FX["PROFILE"], newest, 4, None)]
        NATIVE["denied"](db, **{**current, "expected_profile_version": 3})
        NATIVE["denied"](db, **current, not_before_at_ms=360499)
        NATIVE["admit"](db, **current)
        assert cleanup_candidates(db) == []
        assert db.execute(query, params).fetchall() == []
        receipts = db.execute(
            "SELECT generation_id,admission_provenance,deleted_at_ms "
            "FROM profile_generation_retirement_intents ORDER BY generation_id"
        ).fetchall()
        assert {row["generation_id"] for row in receipts} == {FX["BASE"], FX["CANDIDATE"]}
        assert all(row["admission_provenance"] == "NATIVE_COLD_CURRENT" for row in receipts)
        # Exact response reconciliation survives retirement, but cannot borrow
        # an earlier CURRENT, a different actor/device or a different proof.
        journal = (ROOT / "crates/cloudflare-adapters/src/d1_profile_generation_successor/current_retirement.rs").read_text(
            encoding="utf-8"
        )
        observe = journal.split('const OBSERVE_CURRENT_PROOF_ADMISSION: &str = r#"', 1)[1].split('"#;', 1)[0]
        observation = (FX["TENANT"], FX["PROFILE"], newest, 4,
                       FX["canonical_key"](newest), "1" * 64, "2" * 64,
                       "f" * 64, "f" * 64, FX["OWNER"], FX["DEVICE"])
        assert db.execute(observe, observation).fetchone() is not None
        for index, value in ((2, FX["CANDIDATE"]), (3, 3), (7, "9" * 64),
                             (9, "actor_wrong_test"), (10, "device_wrong_test")):
            wrong = list(observation)
            wrong[index] = value
            assert db.execute(observe, wrong).fetchone() is None
        assert db.execute(
            "SELECT status FROM device_authorizations WHERE generation_id=? AND device_id=?",
            (newest, FX["DEVICE"]),
        ).fetchone()[0] == "ACTIVE"
        assert db.execute("PRAGMA foreign_key_check").fetchall() == []
    finally:
        db.close()


def main() -> int:
    test_staging_legacy_admission()
    test_native_cold_current_still_works_after_additive_migration()
    test_existing_terminal_receipt_survives_schema_upgrade()
    test_signed_old_put_expiry_is_an_admission_fence()
    test_native_current_proof_retires_skipped_ancestor()
    test_cleanup_only_after_terminal_receipt()
    print("Staging legacy D1 exact-key retirement: native proof separation, "
          "owner/device/CURRENT fencing, old-grant revoke, one-way receipt PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
