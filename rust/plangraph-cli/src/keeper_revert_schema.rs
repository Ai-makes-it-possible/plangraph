//! A `close_reverted` event takes back the close before it, so the lock counts only newer closes.

/// Effective Keeper schema version when this native migration is present.
pub const VERSION: u32 = 31;

/// Git path of the native migration, read from the pinned candidate by the landing gate.
pub const PATH: &str = "rust/plangraph-cli/src/keeper_revert_schema.rs";

/// A key is locked while its newest closing event is newer than its newest reversal. The reversal
/// is the one event a locked key accepts, and only while its row is done.
pub const INSTALL: &str = r#"
CREATE OR REPLACE FUNCTION pgk_locked(k TEXT) RETURNS boolean
LANGUAGE sql STABLE SET search_path FROM CURRENT AS $$
    SELECT EXISTS (SELECT 1 FROM events e WHERE e.key = k
                   AND e.type IN ('review_passed','closed_on_decision','answered')
                   AND e.seq > COALESCE((SELECT MAX(r.seq) FROM events r
                                         WHERE r.key = k AND r.type = 'close_reverted'), 0))
        OR EXISTS (SELECT 1 FROM items i WHERE i.key = k AND i.state = 'cancelled')
$$;
CREATE FUNCTION keeper_guard_close_reverted() RETURNS trigger LANGUAGE plpgsql
    SET search_path FROM CURRENT AS $body$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM items WHERE key = NEW.key AND state = 'done') THEN
        RAISE EXCEPTION 'only a done item can be reverted' USING ERRCODE = '23000';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER keeper_guard_close_reverted BEFORE INSERT ON events
    FOR EACH ROW WHEN (NEW.type = 'close_reverted')
    EXECUTE FUNCTION keeper_guard_close_reverted();
DROP TRIGGER trg_events_locked_insert ON events;
CREATE TRIGGER trg_events_locked_insert BEFORE INSERT ON events
    FOR EACH ROW WHEN (NEW.type <> 'close_reverted' AND pgk_locked(NEW.key))
    EXECUTE FUNCTION pgk_reject('key is locked');
"#;

/// Restore the preceding predicate and triggers. Events stay: the log is append-only.
pub const UNINSTALL: &str = r#"
DROP TRIGGER keeper_guard_close_reverted ON events;
DROP FUNCTION keeper_guard_close_reverted();
DROP TRIGGER trg_events_locked_insert ON events;
CREATE TRIGGER trg_events_locked_insert BEFORE INSERT ON events
    FOR EACH ROW WHEN (pgk_locked(NEW.key))
    EXECUTE FUNCTION pgk_reject('key is locked');
CREATE OR REPLACE FUNCTION pgk_locked(k TEXT) RETURNS boolean
LANGUAGE sql STABLE SET search_path FROM CURRENT AS $$
    SELECT EXISTS (SELECT 1 FROM events e WHERE e.key = k
                   AND e.type IN ('review_passed','closed_on_decision','answered'))
        OR EXISTS (SELECT 1 FROM items i WHERE i.key = k AND i.state = 'cancelled')
$$;
"#;

/// Keys that only the reversal keeps unlocked: the preceding predicate would freeze them again.
pub const ROLLBACK_BLOCKERS: &str = "
    SELECT string_agg(DISTINCT r.key, ', ') FROM events r WHERE r.type = 'close_reverted'
    AND NOT EXISTS (SELECT 1 FROM events e WHERE e.key = r.key AND e.seq > r.seq
        AND e.type IN ('review_passed','closed_on_decision','answered','cancelled'))";

/// Run the protected step in either direction with the caller-provided Keeper environment.
#[cfg(unix)]
pub fn migrate(
    rollback: bool,
    config: &std::path::Path,
    dsn: &std::path::Path,
    checkout: &std::path::Path,
    go: &[String],
    backup: &std::path::Path,
) -> Result<serde_json::Value, String> {
    crate::keeper_policy::refresh_preview::deployment::migrate_revert_close(
        rollback, config, dsn, checkout, go, backup,
    )
}
