#![cfg(unix)]

#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
mod keeper_snapshot_cache;
#[path = "../../test_support/python.rs"]
mod test_python;

use serde::Deserialize;
use std::collections::BTreeMap;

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

#[test]
fn migrated_keeper_installs_the_storage_contract() {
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

#[path = "keeper_storage_schema/locking.rs"]
mod locking;

#[path = "keeper_storage_schema/deployment.rs"]
mod deployment;
