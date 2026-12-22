//! The native Keeper schema step of the spec claim gate, applied by `plangraph keeper-restart`.
use std::path::Path;

/// The schema version this step records; the revision reader takes it from this line.
pub const NATIVE_VERSION: u32 = 31;

/// The one relation of the gate, addressed by row kind and item key.
const TABLE: &str = "CREATE TABLE IF NOT EXISTS spec_gate_rows (kind TEXT COLLATE \"C\" NOT NULL, key TEXT COLLATE \"C\" NOT NULL, body TEXT NOT NULL, PRIMARY KEY (kind, key))";

/// Create the relation in every Keeper schema, or in `only`, give it to the roles that update
/// items and record the version. Idempotent.
#[cfg(unix)]
pub fn apply(dsn_file: &Path, only: Option<&str>) -> Result<(), String> {
    let dsn = std::fs::read_to_string(dsn_file)
        .map_err(|error| format!("read migration DSN file: {error}"))?;
    // The driver's error can quote the connection string.
    let mut client = postgres::Client::connect(dsn.trim(), postgres::NoTls)
        .map_err(|_| "spec gate migration cannot connect with the migration DSN")?;
    let step = format!(
        r#"DO $step$
DECLARE target text; holder text;
BEGIN
  FOR target IN SELECT a.schemaname FROM pg_tables a JOIN pg_tables b USING (schemaname)
      WHERE a.tablename = 'schema_migrations' AND b.tablename = 'items'
        AND coalesce(current_setting('plangraph.spec_gate_schema', true), '') IN ('', a.schemaname)
  LOOP
    EXECUTE format('SET LOCAL search_path TO %I', target);
    {TABLE};
    FOR holder IN SELECT DISTINCT grantee FROM information_schema.role_table_grants
        WHERE table_schema = target AND table_name = 'items' AND privilege_type = 'UPDATE'
          AND grantee NOT IN (current_user, 'PUBLIC') LOOP
      EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON spec_gate_rows TO %I', holder);
    END LOOP;
    INSERT INTO schema_migrations (version, name, applied_at)
      VALUES ({NATIVE_VERSION}, 'spec claim gate rows',
              to_char(now() AT TIME ZONE 'utc', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'))
      ON CONFLICT (version) DO NOTHING;
  END LOOP;
END
$step$"#
    );
    client
        .execute(
            "SELECT set_config('plangraph.spec_gate_schema', $1, false)",
            &[&only.unwrap_or_default()],
        )
        .map_err(|error| format!("spec gate migration failed: {error}"))?;
    client
        .batch_execute(&step)
        .map_err(|error| format!("spec gate migration failed: {error}"))
}

/// Keeper itself runs on Unix hosts only.
#[cfg(not(unix))]
pub fn apply(_: &Path, _: Option<&str>) -> Result<(), String> {
    Err("the Keeper schema step requires a Unix host".into())
}
