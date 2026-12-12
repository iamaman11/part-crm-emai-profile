#!/usr/bin/env python3
"""Enforce Phase 2D CQRS/query ownership, privacy and authorization ordering."""

from __future__ import annotations

import argparse
import re
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

QUERY_MODULES = (
    "query.rs",
    "query_clients.rs",
    "query_profiles.rs",
    "query_members.rs",
    "query_mailboxes.rs",
    "query_mail.rs",
    "query_mail_provider.rs",
    "query_global.rs",
)
FORBIDDEN_INNER = (
    "worker::",
    "web_sys::",
    "cloudflare",
    "D1Database",
    "React",
)
FORBIDDEN_DISCOVERY = (
    " LIKE ",
    " GLOB ",
    " MATCH ",
    "COUNT(",
)
PROFILE_NAME_PREDICATE = "AND profile.display_name GLOB ?"
PROFILE_DIRECTORY_IMPL = "impl ProfileReadModelPort for D1QueryRepository"
CONFIDENTIAL_SINKS = (
    "println!(",
    "eprintln!(",
    "dbg!(",
    "tracing::",
    "log::",
    "AuditPort",
    "IntegrationEvent",
    "telemetry",
)
WEB_STORAGE_SINKS = (
    "localStorage",
    "sessionStorage",
    "indexedDB",
    "console.",
)


def fail(message: str) -> None:
    raise AssertionError(message)


def read(path: Path) -> str:
    if not path.is_file():
        fail(f"required Phase 2D file missing: {path}")
    return path.read_text(encoding="utf-8")


def sql_literals(source: str) -> str:
    return "\n".join(re.findall(r'r#"(.*?)"#', source, flags=re.DOTALL))


def assert_no_discovery_sql(name: str, source: str) -> None:
    if name == "d1_query.rs" and PROFILE_DIRECTORY_IMPL in source:
        before, _, profile_directory = source.partition(PROFILE_DIRECTORY_IMPL)
        directory, _, after = profile_directory.partition("impl ClientProfileReadModelPort")
        # Permit literal display-name filtering only in the bounded, grant-scoped profile list.
        if directory.count(PROFILE_NAME_PREDICATE) == 1 and all(marker in directory for marker in (
            "WHERE profile.tenant_id = ?",
            "membership.status = 'ACTIVE'",
            "grant_row.profile_id = profile.profile_id",
            "LIMIT ?",
            "literal_search_pattern(filter.search())",
        )):
            source = before + directory.replace(PROFILE_NAME_PREDICATE, "", 1) + after
    sql = sql_literals(source)
    for fragment in FORBIDDEN_DISCOVERY:
        if fragment.lower() in sql.lower():
            fail(f"unbounded/fuzzy query predicate is prohibited in {name}: {fragment}")


def assert_no_confidential_sinks(name: str, source: str) -> None:
    lowered = source.lower()
    for sink in CONFIDENTIAL_SINKS:
        if sink.lower() in lowered:
            fail(f"confidential Client Mail data must not reach logging/audit/event sinks in {name}: {sink}")


def enforce(root: Path) -> None:
    ports = root / "crates" / "application-ports" / "src"
    for name in QUERY_MODULES:
        source = read(ports / name)
        for fragment in FORBIDDEN_INNER:
            if fragment.lower() in source.lower():
                fail(f"provider/runtime leakage in application query port {name}: {fragment}")

    query_root = root / "crates" / "use-cases-query" / "src"
    application = read(query_root / "lib.rs")
    contact_application = read(query_root / "contact.rs")
    mail_application = read(query_root / "mail.rs")
    for name, source in (
        ("lib.rs", application),
        ("contact.rs", contact_application),
        ("mail.rs", mail_application),
    ):
        for fragment in FORBIDDEN_INNER:
            if fragment.lower() in source.lower():
                fail(f"provider/runtime leakage in use-cases-query/{name}: {fragment}")
    assert_no_confidential_sinks("use-cases-query/mail.rs", mail_application)

    required_functions = (
        "list_clients",
        "list_profiles",
        "list_members",
        "list_mailboxes",
        "search_global_exact",
        "list_client_mail_eligibility",
    )
    for function in required_functions:
        marker = f"pub async fn {function}"
        if marker not in application:
            fail(f"missing application-owned query function: {function}")

    global_start = application.index("pub async fn search_global_exact")
    global_end = application.index("pub async fn list_client_mail_eligibility", global_start)
    global_body = application[global_start:global_end]
    authorize_at = global_body.find("authorize(")
    project_at = global_body.find(".search_exact(")
    if authorize_at < 0 or project_at < 0 or authorize_at >= project_at:
        fail("global search must authorize before projection")

    list_pairs = (
        ("list_clients", ".list_clients("),
        ("list_profiles", ".list_profiles("),
        ("list_members", ".list_members("),
        ("list_mailboxes", ".list_mailboxes("),
        ("list_client_mail_eligibility", ".list_eligible_mailboxes_for_client("),
    )
    for function, projection_marker in list_pairs:
        start = application.index(f"pub async fn {function}")
        next_fn = application.find("\npub async fn ", start + 1)
        body = application[start : next_fn if next_fn >= 0 else len(application)]
        authorize_at = body.find("authorize(")
        project_at = body.find(projection_marker)
        if authorize_at < 0 or project_at < 0 or authorize_at >= project_at:
            fail(f"{function} must authorize before projection")

    contact_auth = contact_application.find("authorize(")
    contact_hmac = contact_application.find("derive_exact_lookup_candidates(")
    contact_project = contact_application.find(".find_visible_clients_by_exact_contact(")
    if min(contact_auth, contact_hmac, contact_project) < 0 or not (
        contact_auth < contact_hmac < contact_project
    ):
        fail("exact contact query must authorize before HMAC derivation and projection")
    if "MAX_LOOKUP_KEY_CANDIDATES" not in contact_application or "MAX_EXACT_CONTACT_MATCHES" not in contact_application:
        fail("exact contact query must bound key rotation and result cardinality")

    for function, provider_marker in (
        ("search_client_mailbox_messages", ".search_messages("),
        ("get_client_mailbox_message", ".get_message("),
    ):
        start = mail_application.index(f"pub async fn {function}")
        next_fn = mail_application.find("\npub async fn ", start + 1)
        body = mail_application[start : next_fn if next_fn >= 0 else len(mail_application)]
        authorize_at = body.find("authorize(")
        eligibility_at = body.find(".is_mailbox_eligible(")
        provider_at = body.find(provider_marker)
        if min(authorize_at, eligibility_at, provider_at) < 0 or not (
            authorize_at < eligibility_at < provider_at
        ):
            fail(f"{function} must authorize and prove eligibility before provider fetch")

    global_port = read(ports / "query_global.rs")
    for typed_id in ("ClientId", "ProfileId", "ActorId", "MailboxBindingId"):
        if typed_id not in global_port:
            fail(f"global search is missing typed opaque identity {typed_id}")
    if "String" in global_port.split("pub enum GlobalSearchKey", 1)[1].split("}", 1)[0]:
        fail("global search key must not accept arbitrary String variants")

    mail_port = read(ports / "query_mail_provider.rs")
    for sensitive_type in ("MailMessageSummary", "MailMessageBody", "MailboxMessageReference"):
        marker = f"pub struct {sensitive_type}"
        start = mail_port.find(marker)
        if start < 0:
            fail(f"missing provider-neutral mail contract: {sensitive_type}")
        derive_start = mail_port.rfind("#[derive(", 0, start)
        derive_end = mail_port.find(")]", derive_start, start) if derive_start >= 0 else -1
        if derive_start >= 0 and derive_end >= 0 and "Debug" in mail_port[derive_start:derive_end]:
            fail(f"confidential mail type must not derive Debug: {sensitive_type}")
    if "MAX_MAIL_BODY_BYTES" not in mail_port:
        fail("mail body must have an explicit byte bound")

    adapters = root / "crates" / "cloudflare-adapters" / "src"
    d1_query = read(adapters / "d1_query.rs")
    d1_global = read(adapters / "d1_global_query.rs")
    d1_contact = read(adapters / "d1_contact_query.rs")
    for name, source in (
        ("d1_query.rs", d1_query),
        ("d1_global_query.rs", d1_global),
        ("d1_contact_query.rs", d1_contact),
    ):
        assert_no_discovery_sql(name, source)
    combined = d1_query + "\n" + d1_global + "\n" + d1_contact
    if "secret_handle" in combined:
        fail("query projection must never read mailbox secret handles")
    if "client_contact_points" in d1_global:
        fail("global search must not scan contact storage")

    contact_sql = sql_literals(d1_contact)
    for required in (
        "client_contact_points",
        "exact_lookup_token",
        "lookup_key_version",
        "client_grants",
        "membership.status = 'ACTIVE'",
        "LIMIT ?",
    ):
        if required not in contact_sql:
            fail(f"exact contact D1 query missing grant-safe indexed predicate: {required}")

    cloud_fake = read(adapters / "fake_mail_query.rs")
    bridge_fake = read(root / "apps" / "profile-bridge" / "src" / "fake_mail_query.rs")
    for name, source in (
        ("cloudflare-adapters/fake_mail_query.rs", cloud_fake),
        ("profile-bridge/fake_mail_query.rs", bridge_fake),
    ):
        if "ClientMailProviderQueryPort" not in source or "MailMessageBody::new" not in source:
            fail(f"synthetic Client Mail adapter must implement the provider-neutral full-body contract: {name}")
        assert_no_confidential_sinks(name, source)
    for forbidden in ("worker::", "D1Database", "secret_handle", "std::fs", "std::process"):
        if forbidden.lower() in cloud_fake.lower():
            fail(f"fake cloud mail adapter must not execute real provider/storage runtime: {forbidden}")
    for forbidden in ("std::fs", "std::process", "Command::", "windows_native"):
        if forbidden.lower() in bridge_fake.lower():
            fail(f"fake Bridge mail adapter must not execute device/runtime side effects: {forbidden}")

    client_mail_ui = read(root / "frontend" / "src" / "features" / "clients" / "ClientMailPanel.tsx")
    client_mail_api = read(root / "frontend" / "src" / "features" / "clients" / "api.ts")
    if (
        "../../shared/api/generated/operations" not in client_mail_api
        or "searchClientMailOperation" not in client_mail_api
        or "getClientMailMessageOperation" not in client_mail_api
    ):
        fail("Client Mail feature adapter must consume canonical generated query operations")
    for sink in WEB_STORAGE_SINKS:
        if sink.lower() in client_mail_ui.lower():
            fail(f"Client Mail UI must not persist or log query/message data: {sink}")

    if "profile_client_assignments" not in d1_query:
        fail("profile read projection must preserve assignment linkage")
    profile_sql = d1_query.split("impl ProfileReadModelPort", 1)[1].split("impl MemberReadModelPort", 1)[0]
    if "profile_grants" not in profile_sql:
        fail("profile read projection must authorize through profile grants")
    # A linked Client's *name* is independently authorized for display. Such a
    # grant may only appear in the LEFT JOIN which projects this optional name;
    # it must never enter Profile visibility/operation WHERE predicates.
    client_name_joins = re.compile(
        r"LEFT JOIN clients AS client\s+ON.*?(?=\bWHERE profile\.tenant_id\s*=\s*\?)",
        re.DOTALL,
    )
    joins = client_name_joins.findall(profile_sql)
    if len(joins) != 2 or any(
        "client_grants" not in join
        or "client_member.status = 'ACTIVE'" not in join
        or "client_member.role = 'TENANT_OWNER'" not in join
        for join in joins
    ):
        fail("linked Client name must require separate active membership and Client grant in both profile projections")
    outside_client_name_joins = client_name_joins.sub("", profile_sql)
    if "client_grants" in outside_client_name_joins:
        fail("profile assignment/client grants must not become profile authorization")


def self_test() -> None:
    adapters = ROOT / "crates" / "cloudflare-adapters" / "src"
    profile_directory = read(adapters / "d1_query.rs")
    for name, source in (
        ("d1_global_query.rs", f'r#" SELECT profile_id WHERE 1 {PROFILE_NAME_PREDICATE} "#'),
        ("d1_query.rs", profile_directory.replace("literal_search_pattern(filter.search())", "filter.search()")),
        ("d1_query.rs", profile_directory.replace(PROFILE_NAME_PREDICATE, 2 * PROFILE_NAME_PREDICATE)),
    ):
        try:
            assert_no_discovery_sql(name, source)
        except AssertionError:
            continue
        fail(f"unsafe display-name query fixture passed: {name}")

    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        ports = root / "crates" / "application-ports" / "src"
        ports.mkdir(parents=True)
        for name in QUERY_MODULES:
            (ports / name).write_text("pub trait Safe {}\n", encoding="utf-8")
        (ports / "query_global.rs").write_text(
            "pub enum GlobalSearchKey { Raw(String) }\nClientId ProfileId ActorId MailboxBindingId\n",
            encoding="utf-8",
        )
        query_root = root / "crates" / "use-cases-query" / "src"
        query_root.mkdir(parents=True)
        query_root.joinpath("lib.rs").write_text("worker::Env\n", encoding="utf-8")
        query_root.joinpath("contact.rs").write_text("pub async fn unsafe_contact() {}\n", encoding="utf-8")
        query_root.joinpath("mail.rs").write_text("pub async fn unsafe_mail() {}\n", encoding="utf-8")
        adapters = root / "crates" / "cloudflare-adapters" / "src"
        adapters.mkdir(parents=True)
        adapters.joinpath("d1_query.rs").write_text(
            'let sql = r#" SELECT COUNT(*) FROM clients "#;', encoding="utf-8"
        )
        adapters.joinpath("d1_global_query.rs").write_text(
            'let sql = r#" SELECT secret_handle FROM mailbox_bindings "#;', encoding="utf-8"
        )
        adapters.joinpath("d1_contact_query.rs").write_text(
            'let sql = r#" SELECT value FROM client_contact_points WHERE value LIKE ? "#;', encoding="utf-8"
        )
        try:
            enforce(root)
        except AssertionError:
            return
        raise AssertionError("Phase 2D negative fixture unexpectedly passed")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        print("Phase 2D query negative fixtures rejected as expected.")
        return 0
    enforce(args.root)
    print("Phase 2D query ownership, privacy and authorization boundaries passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
