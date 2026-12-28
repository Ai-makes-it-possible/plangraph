//! Restore a consistent starting schema and verify the grants after replay.
use postgres::Client;

/// Remove the objects and markers for migrations 31 and 32 before replaying them.
pub(super) fn restore_version_30(admin: &mut Client, schema: &str, backup_role: &str) {
    admin
        .batch_execute(&format!(
            "SET search_path TO {schema};
             DROP FUNCTION keeper_advance_snapshot_read_revision() CASCADE;
             DROP TABLE keeper_snapshot_read_revision;
             DROP TABLE decision_import_lines, decision_imports, decision_import_parts, decision_rows;
             DROP FUNCTION keeper_immutable_decision();
             DELETE FROM schema_migrations WHERE version IN (31, 32);
             GRANT SELECT ON ALL TABLES IN SCHEMA {schema} TO {backup_role};
             GRANT SELECT ON ALL SEQUENCES IN SCHEMA {schema} TO {backup_role}"
        ))
        .unwrap();
}

/// Verify all applied versions and the runtime role's read and append rights.
pub(super) fn check_runtime_access(reader: &mut Client, schema: &str) {
    let mut txn = reader.transaction().unwrap();
    txn.batch_execute(&format!("SET LOCAL search_path TO {schema}"))
        .unwrap();
    let revision_access = txn
        .query_one(
            "SELECT revision, has_table_privilege('keeper_snapshot_read_revision',
                'insert, update, delete, truncate, references, trigger'),
             (SELECT array_agg(version ORDER BY version) FROM schema_migrations
              WHERE version >= 30) FROM keeper_snapshot_read_revision",
            &[],
        )
        .unwrap();
    assert_eq!(revision_access.get::<_, i64>(0), 0);
    assert!(!revision_access.get::<_, bool>(1));
    assert_eq!(revision_access.get::<_, Vec<i32>>(2), [30, 31, 32]);

    for query in [
        "INSERT INTO decision_imports(commit_sha,blob_sha256,line_count,next_id,imported_by)
         VALUES ('fixture','fixture',1,9000,'fixture') RETURNING id",
        "INSERT INTO decision_import_lines(import_id,line_no,line)
         SELECT id,1,'fixture line' FROM decision_imports WHERE blob_sha256='fixture' RETURNING line_no",
        "INSERT INTO decision_import_parts VALUES ('fixture',1,1,'fixture line') RETURNING part",
        "INSERT INTO decision_rows(id,project,line,kind,recorded_by)
         VALUES (45,'fixture','fixture','decision','fixture') RETURNING seq",
    ] {
        txn.query_one(query, &[]).unwrap();
    }
    txn.rollback().unwrap();
}
