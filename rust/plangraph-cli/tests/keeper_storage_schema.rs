/// Expose an empty test list where the Unix fixtures are unavailable.
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    harness::run([(harness::trials!["";], true, false)])
}

#[cfg(unix)]
#[path = "../src/keeper_policy/refresh_preview/python/feeder_backoff/attempt_filter.rs"]
mod attempt_filter;
#[cfg(unix)]
#[path = "keeper_storage_schema/examples_inputs.rs"]
mod examples_inputs;
#[path = "keeper_storage_schema/harness.rs"]
mod harness;
#[cfg(unix)]
mod keeper_batch_graph;
#[cfg(unix)]
#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[cfg(unix)]
mod keeper_snapshot_cache;
#[cfg(unix)]
#[path = "../../test_support/python.rs"]
mod test_python;

#[cfg(unix)]
use serde::Deserialize;
#[cfg(unix)]
use std::collections::BTreeMap;

#[cfg(unix)]
const TESTS: &[harness::Trial] = harness::trials!["";
    locking::test_insert_or_replace_done_row_aborts,
    locking::test_insert_or_replace_cancelled_row_aborts,
    locking::test_open_without_create_still_refuses_a_non_keeper_file,
    locking::test_lock_pg_queries_live_pg_locks_and_keeps_postboot_holder,
    locking::test_ddl_and_writable_schema_denied,
    examples_inputs::every_file_the_examples_generator_reads_selects_the_postgres_suite,
    examples_inputs::the_guard_drops_its_schema_passed_or_failed,
    examples_inputs::a_given_dsn_is_used_and_no_local_server_is_started,
    migrated_keeper_installs_the_storage_contract,
    feeder_backoff_attempt_lookup_passes_an_escaped_nul,
    deployment::candidate_native_migration_raises_landing_schema,
    deployment::deployment_backfill_and_restore_preserve_legacy_rows,
    install_fault::install_fault_rows_are_written_once_and_end_with_their_answer,
];

/// Tests without a PostgreSQL DSN are reported as ignored; CI always sets the DSN.
#[cfg(unix)]
fn main() -> std::process::ExitCode {
    let postgres = keeper_batch_graph::postgres_available();
    harness::run([
        (TESTS, true, false),
        (keeper_batch_graph::LOCAL_TESTS, true, false),
        (keeper_batch_graph::POSTGRES_TESTS, postgres, false),
        (keeper_batch_graph::OPTIMIZED_TESTS, postgres, true),
        (keeper_snapshot_cache::TESTS, postgres, false),
        (keeper_snapshot_cache::LOCAL_TESTS, true, false),
        keeper_snapshot_cache::send_timeout_tests(postgres),
    ])
}

#[cfg(unix)]
#[derive(Debug, Deserialize)]
struct StorageSchema {
    has_admin_ctx: bool,
    columns: BTreeMap<String, Vec<String>>,
    types: BTreeMap<String, Vec<String>>,
    nullable_columns: BTreeMap<String, Vec<String>>,
    indexes: BTreeMap<String, String>,
    triggers: BTreeMap<String, String>,
    versions: Vec<u32>,
}

#[cfg(unix)]
pub(crate) fn migrated_keeper_installs_the_storage_contract() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = r#"
import json, os, sys
from contextlib import closing
import psycopg
from psycopg import sql
from plangraph.keeper.db import open_db

with closing(open_db(sys.argv[1], create=True)) as conn:
    schema = sql.Identifier(conn.schema)
    try:
        columns = {}
        nullable_columns = {}
        types = {}
        for table, column, nullable, data_type in conn.execute(
            'SELECT table_name, column_name, is_nullable, data_type FROM information_schema.columns '
            'WHERE table_schema = current_schema() ORDER BY table_name, ordinal_position'
        ):
            columns.setdefault(table, []).append(column)
            types.setdefault(table, []).append(data_type)
            if nullable == 'YES':
                nullable_columns.setdefault(table, []).append(column)
        indexes = dict(tuple(row) for row in conn.execute(
            'SELECT indexname, indexdef FROM pg_indexes WHERE schemaname = current_schema()'
        ))
        triggers = dict(tuple(row) for row in conn.execute(
            'SELECT tgname, pg_get_triggerdef(pg_trigger.oid) FROM pg_trigger '
            'JOIN pg_class ON tgrelid = pg_class.oid JOIN pg_namespace ON relnamespace = pg_namespace.oid '
            'WHERE nspname = current_schema() AND NOT tgisinternal'
        ))
        versions = [row[0] for row in conn.execute('SELECT version FROM schema_migrations ORDER BY version')]
        has_admin_ctx = conn.execute("SELECT to_regclass('_admin_ctx') IS NOT NULL").fetchone()[0]
        print(json.dumps(dict(has_admin_ctx=has_admin_ctx, columns=columns, nullable_columns=nullable_columns, types=types,
                              indexes=indexes, triggers=triggers, versions=versions)))
    finally:
        with psycopg.connect(os.environ['PG_DSN'], autocommit=True) as admin:
            admin.execute(sql.SQL('DROP SCHEMA {} CASCADE').format(schema))
"#;
    let Some(mut python) = keeper_postgres::command() else {
        return;
    };
    let output = python
        .arg(fixture)
        .arg(temp.path().join("keeper.db"))
        .output()
        .unwrap();
    if output.status.code() == Some(77) {
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let schema: StorageSchema = serde_json::from_slice(&output.stdout).unwrap();
    assert!(!schema.has_admin_ctx);
    for (table, columns, types, nullable) in [
        (
            "placement_rule_revision",
            &["id", "revision"][..],
            &["bigint", "bigint"][..],
            &[][..],
        ),
        (
            "placement_rule_values",
            &["scope", "host", "key", "value"][..],
            &["text", "text", "text", "text"][..],
            &[][..],
        ),
        (
            "placement_rule_audit",
            &["revision", "actor", "edit", "previous", "ts"][..],
            &["bigint", "text", "text", "text", "text"][..],
            &["previous"][..],
        ),
    ] {
        assert_eq!(schema.columns[table], columns);
        assert_eq!(schema.types[table], types);
        assert_eq!(
            schema
                .nullable_columns
                .get(table)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            nullable
        );
    }
    assert_eq!(schema.versions, (1..=29).collect::<Vec<_>>());
    assert_eq!(
        schema.columns["metrics"],
        ["day", "metric", "value", "source", "computed_at"]
    );
    assert_eq!(
        schema.columns["bus_hosts"],
        [
            "host",
            "node_id",
            "key_id",
            "endpoint",
            "health",
            "last_seen",
            "updated_ts"
        ]
    );
    assert_eq!(
        schema.columns["messages"],
        [
            "seq",
            "from",
            "to",
            "body",
            "trace_id",
            "key",
            "run_id",
            "attempt_n",
            "ack_state",
            "ts",
            "prev_hash",
            "hash",
            "posted_by"
        ]
    );
    assert_eq!(
        schema.columns["oversight_tokens"],
        [
            "id",
            "token_sha256",
            "principal",
            "generation",
            "scope",
            "minted_by",
            "go_decision",
            "mint_reason",
            "created_at",
            "expires_at",
            "revoked_at"
        ]
    );
    assert_eq!(
        schema.nullable_columns["oversight_tokens"],
        ["minted_by", "go_decision", "mint_reason", "revoked_at"]
    );
    assert_eq!(
        schema.columns["oversight_ops"],
        [
            "id",
            "ts",
            "token_id",
            "principal",
            "generation",
            "batch_ref",
            "op_index",
            "op",
            "key",
            "finding_id",
            "reason",
            "outcome",
            "code",
            "event_seq"
        ]
    );
    assert_eq!(
        schema.nullable_columns["oversight_ops"],
        ["key", "code", "event_seq"]
    );
    for table in ["message_nonces", "message_envelopes"] {
        assert!(schema.columns.contains_key(table), "missing table {table}");
    }
    for name in [
        "idx_messages_trace_id",
        "idx_messages_key_ts",
        "idx_messages_ts",
    ] {
        assert!(schema.indexes.contains_key(name), "missing index {name}");
    }
    let alarm_index = &schema.indexes["idx_projector_alarms_open"];
    for clause in [
        "UNIQUE INDEX",
        "(kind, workflow_id, key)",
        "cleared_at IS NULL",
    ] {
        assert!(
            alarm_index.contains(clause),
            "missing {clause}: {alarm_index}"
        );
    }
    for name in [
        "trg_messages_no_update",
        "trg_messages_no_delete",
        "trg_oversight_tokens_append_only_delete",
        "trg_oversight_tokens_append_only_truncate",
        "trg_oversight_ops_append_only_update",
        "trg_oversight_ops_append_only_delete",
    ] {
        assert!(schema.triggers.contains_key(name), "missing trigger {name}");
    }
    let revoke_guard = schema.triggers["trg_oversight_tokens_revoke_only_update"].to_lowercase();
    for field in ["created_at", "minted_by", "go_decision", "mint_reason"] {
        assert!(revoke_guard.contains(&format!("old.{field}")));
        assert!(revoke_guard.contains(&format!("new.{field}")));
    }
}

#[cfg(unix)]
#[path = "keeper_storage_schema/locking.rs"]
mod locking;

#[cfg(unix)]
#[path = "keeper_storage_schema/deployment.rs"]
mod deployment;

#[cfg(unix)]
#[path = "keeper_storage_schema/install_fault.rs"]
mod install_fault;

/// Another record's escaped NUL does not break the feeder's attempt lookup on PostgreSQL.
#[cfg(unix)]
pub(crate) fn feeder_backoff_attempt_lookup_passes_an_escaped_nul() {
    use pg_worker_core::test_postgres::{authorized_dsn, tools, Fixture};
    use std::time::{Duration, Instant};

    let authorized = authorized_dsn();
    let fixture = match &authorized {
        Some(_) => None,
        None => tools(&std::env::var_os("PATH").unwrap_or_default()).map(|bin| {
            let until = Instant::now() + Duration::from_secs(120);
            Fixture::start(&bin, until, |path| std::process::Command::new(path))
                .expect("start disposable Keeper database")
        }),
    };
    let Some(dsn) = authorized.as_deref().or(fixture.as_ref().map(Fixture::dsn)) else {
        eprintln!("SKIP keeper fixture: no local PostgreSQL server tools or test DSN");
        return;
    };
    let mut database = postgres::Client::connect(dsn, postgres::NoTls).unwrap();
    // The columns the lookup reads, in a table that ends with this session.
    database
        .batch_execute("CREATE TEMPORARY TABLE events (seq BIGINT, key TEXT, payload TEXT)")
        .unwrap();
    let rows = [
        (
            "demo:ONE",
            serde_json::json!({"kind":"feeder_reserved","attempt":"mine","host":"alpha"}),
        ),
        (
            "demo:TWO",
            serde_json::json!({"kind":"feeder_reserved","attempt":"other","host":"a\u{0}b"}),
        ),
        ("demo:THREE", serde_json::json!({"reason":"x\u{0}y"})),
    ];
    for (seq, (key, payload)) in (1_i64..).zip(rows) {
        database
            .execute(
                "INSERT INTO events VALUES ($1,$2,$3)",
                &[&seq, &key, &payload.to_string()],
            )
            .unwrap();
    }
    let filter = attempt_filter::attempt_filter(true, "feeder_reserved").replace('?', "$1");
    let found: Vec<String> = database
        .query(
            &format!("SELECT e.key FROM events e {filter} ORDER BY e.seq"),
            &[&"mine"],
        )
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    assert_eq!(found, ["demo:ONE"]);
}
