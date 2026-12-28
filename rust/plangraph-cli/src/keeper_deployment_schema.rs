//! Additive Keeper deployment state. The legacy event sequence and item rows stay readable.

/// The minimum native schema needed by the default decision source.
pub const VERSION: u32 = 30;

/// The latest schema installed by protected migration administration.
pub const LATEST: u32 = 32;

/// Native migrations in installation order.
pub const INSTALLS: &[(u32, &str, &str)] = &[
    (30, "native_deployment_state", DEPLOYMENT_STATE),
    (31, "native_decision_rows", DECISION_ROWS),
    (32, "snapshot_read_revision", SNAPSHOT_READ_REVISION),
];

/// Deployment-state fixture SQL for callers that specifically exercise version 30.
pub const INSTALL: &str = DEPLOYMENT_STATE;

/// Verify a copy's backup and print its named-close and readiness deltas.
#[cfg(unix)]
pub fn rehearse(
    config: &std::path::Path,
    close_keys: &std::path::Path,
    dsn: &std::path::Path,
    backup_dsn: &std::path::Path,
) -> Result<serde_json::Value, String> {
    crate::keeper_policy::refresh_preview::deployment::rehearse(config, close_keys, dsn, backup_dsn)
}

/// Git path of the native migration, read from the pinned candidate by the landing gate.
pub const PATH: &str = "rust/plangraph-cli/src/keeper_deployment_schema.rs";

/// Migrate only historical done rows, with a separate audit relation for native changes.
pub const DEPLOYMENT_STATE: &str = r#"
CREATE TABLE keeper_deployment (
    key TEXT COLLATE "C" NOT NULL,
    epoch BIGINT NOT NULL,
    close_seq BIGINT NOT NULL,
    disposition TEXT NOT NULL CHECK (disposition IN ('unknown', 'nothing_to_deploy', 'pending', 'deployed')),
    landing JSONB NOT NULL DEFAULT '[]',
    duties JSONB NOT NULL DEFAULT '[]',
    reason TEXT,
    PRIMARY KEY (key, epoch, close_seq)
);
CREATE TABLE keeper_deployment_audit (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    key TEXT COLLATE "C" NOT NULL,
    event_seq BIGINT NOT NULL,
    kind TEXT NOT NULL,
    detail JSONB NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp()
);
CREATE TABLE keeper_deployed_edges (
    src TEXT COLLATE "C" NOT NULL,
    dst TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (src, dst)
);
CREATE VIEW keeper_current_deployment AS
    SELECT DISTINCT ON (d.key) d.*
    FROM keeper_deployment d JOIN items i ON i.key = d.key AND i.epoch = d.epoch
    WHERE i.state = 'done'
    ORDER BY d.key, d.close_seq DESC;
CREATE FUNCTION keeper_fence_deployed_claim() RETURNS trigger LANGUAGE plpgsql
    SET search_path FROM CURRENT AS $body$
BEGIN
    IF NEW.state='claimed' AND OLD.state='open' AND EXISTS (
        SELECT 1 FROM keeper_deployed_edges r JOIN edges e USING (src,dst)
        LEFT JOIN keeper_current_deployment d ON d.key=e.dst AND d.disposition='deployed'
        WHERE e.src=NEW.key AND d.key IS NULL
    ) THEN
        RAISE check_violation USING MESSAGE = 'unfinished deployed dependency';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER keeper_fence_deployed_claim BEFORE UPDATE OF state ON items
    FOR EACH ROW WHEN (OLD.state='open' AND NEW.state='claimed')
    EXECUTE FUNCTION keeper_fence_deployed_claim();
CREATE FUNCTION keeper_reconcile_deployed_edge() RETURNS trigger LANGUAGE plpgsql
    SET search_path FROM CURRENT AS $body$
BEGIN
    IF TG_OP='UPDATE' THEN
        UPDATE keeper_deployed_edges SET src=NEW.src,dst=NEW.dst
        WHERE src=OLD.src AND dst=OLD.dst;
    ELSIF NOT EXISTS (SELECT 1 FROM edges WHERE src=OLD.src AND dst=OLD.dst) THEN
        DELETE FROM keeper_deployed_edges WHERE src=OLD.src AND dst=OLD.dst;
    END IF;
    RETURN NULL;
END;
$body$;
CREATE TRIGGER keeper_remap_deployed_edge AFTER UPDATE OF src,dst ON edges
    FOR EACH ROW EXECUTE FUNCTION keeper_reconcile_deployed_edge();
CREATE CONSTRAINT TRIGGER keeper_cleanup_deployed_edge AFTER DELETE ON edges
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION keeper_reconcile_deployed_edge();
WITH backfill AS (
    INSERT INTO keeper_deployment (key, epoch, close_seq, disposition, reason)
    SELECT i.key, i.epoch, COALESCE(e.seq, 0), 'unknown', 'historical'
    FROM items i LEFT JOIN LATERAL (
        SELECT seq FROM events WHERE key = i.key
        AND type IN ('review_passed', 'closed_on_decision', 'answered', 'state_set', 'legacy_state_set')
        ORDER BY seq DESC LIMIT 1
    ) e ON TRUE
    WHERE i.state = 'done'
    RETURNING key, close_seq
)
INSERT INTO keeper_deployment_audit (key, event_seq, kind, detail)
SELECT key, close_seq, 'backfill', '{"disposition":"unknown"}'::jsonb FROM backfill;
"#;

/// Preserve original line delimiters while keeping native rows independently addressable.
pub const DECISION_ROWS: &str = r#"
CREATE TABLE decision_imports (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    commit_sha TEXT NOT NULL,
    blob_sha256 TEXT NOT NULL,
    line_count BIGINT NOT NULL,
    next_id BIGINT NOT NULL CHECK (next_id > 0),
    imported_by TEXT NOT NULL,
    imported_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    base_import_id BIGINT REFERENCES decision_imports(id),
    highest_seq BIGINT NOT NULL DEFAULT 0 CHECK (highest_seq >= 0)
);
CREATE TABLE decision_import_lines (
    import_id BIGINT NOT NULL REFERENCES decision_imports(id),
    line_no BIGINT NOT NULL,
    line TEXT NOT NULL,
    PRIMARY KEY (import_id, line_no)
);
CREATE TABLE decision_import_parts (
    blob_sha256 TEXT NOT NULL,
    part INT NOT NULL CHECK (part > 0),
    parts INT NOT NULL CHECK (parts >= part),
    content TEXT NOT NULL,
    PRIMARY KEY (blob_sha256, part)
);
CREATE TABLE decision_rows (
    seq BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    id BIGINT UNIQUE CHECK (id > 0),
    project TEXT NOT NULL,
    line TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('decision', 'go', 'carried')),
    request_sha256 TEXT UNIQUE,
    recorded_by TEXT NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (id IS NOT NULL OR kind = 'carried')
);
CREATE FUNCTION keeper_immutable_decision() RETURNS trigger LANGUAGE plpgsql AS $body$
BEGIN
    RAISE EXCEPTION 'decision ledger is append-only' USING ERRCODE = '55000';
END;
$body$;
CREATE TRIGGER immutable_decision_imports BEFORE UPDATE OR DELETE OR TRUNCATE ON decision_imports
    FOR EACH STATEMENT EXECUTE FUNCTION keeper_immutable_decision();
CREATE TRIGGER immutable_decision_import_lines BEFORE UPDATE OR DELETE OR TRUNCATE ON decision_import_lines
    FOR EACH STATEMENT EXECUTE FUNCTION keeper_immutable_decision();
CREATE TRIGGER immutable_decision_import_parts BEFORE UPDATE OR DELETE OR TRUNCATE ON decision_import_parts
    FOR EACH STATEMENT EXECUTE FUNCTION keeper_immutable_decision();
CREATE TRIGGER immutable_decision_rows BEFORE UPDATE OR DELETE OR TRUNCATE ON decision_rows
    FOR EACH STATEMENT EXECUTE FUNCTION keeper_immutable_decision();
"#;

/// Grant the runtime role only the access needed by each migration's callers.
pub fn grants(version: u32, quoted_role: &str) -> Result<String, String> {
    let sql = match version {
        30 => format!(
            "GRANT SELECT ON keeper_current_deployment TO {quoted_role};
             GRANT SELECT,INSERT,UPDATE ON keeper_deployment TO {quoted_role};
             GRANT SELECT,INSERT ON keeper_deployment_audit TO {quoted_role};
             GRANT SELECT,INSERT,UPDATE,DELETE ON keeper_deployed_edges TO {quoted_role};
             GRANT USAGE ON SEQUENCE keeper_deployment_audit_id_seq TO {quoted_role}"
        ),
        31 => format!(
            "REVOKE ALL ON decision_imports, decision_import_lines,
                decision_import_parts, decision_rows FROM {quoted_role}, PUBLIC;
             GRANT SELECT, INSERT ON decision_imports, decision_import_lines,
                decision_import_parts, decision_rows TO {quoted_role}"
        ),
        32 => format!("GRANT SELECT ON keeper_snapshot_read_revision TO {quoted_role}"),
        _ => {
            return Err(format!(
                "native migration {version} has no runtime grant declaration"
            ))
        }
    };
    Ok(sql)
}

/// Run native migration administration with the caller-provided Keeper environment.
#[cfg(unix)]
pub fn migrate(
    config: &std::path::Path,
    dsn: &std::path::Path,
    backup_dsn: &std::path::Path,
    checkout: &std::path::Path,
    go: &[String],
    backup: &std::path::Path,
) -> Result<serde_json::Value, String> {
    crate::keeper_policy::refresh_preview::deployment::migrate(
        config, dsn, backup_dsn, checkout, go, backup,
    )
}

/// Filter projected duties in caller scope before reporting pair and item counts.
pub const OUTSTANDING: &str = r#"
            WITH filters AS (
                SELECT ?::text::jsonb scope, ?::text project, ?::text host, ?::text unit
            ), pairs AS (
                SELECT i.project, d.key, pair->>'host' host, pair->>'unit' unit,
                       COALESCE(pair->>'disposition', 'pending') disposition,
                       pair->>'hold' hold
                FROM keeper_current_deployment d JOIN items i USING (key)
                CROSS JOIN filters f CROSS JOIN LATERAL jsonb_array_elements(d.duties) pair
                WHERE d.disposition='pending' AND (f.scope IS NULL OR jsonb_exists(f.scope, i.project))
                  AND (f.project IS NULL OR f.project=i.project)
                  AND (f.host IS NULL OR f.host=pair->>'host')
                  AND (f.unit IS NULL OR f.unit=pair->>'unit')
            ), outstanding AS (
                SELECT project,key,host,unit FROM pairs WHERE disposition='pending'
            ), held AS (
                SELECT project,key,host,unit,hold FROM pairs WHERE disposition='held'
            )
            SELECT jsonb_build_object(
                'items', (SELECT count(DISTINCT key) FROM outstanding),
                'pair_count', (SELECT count(*) FROM outstanding),
                'pairs', (SELECT COALESCE(jsonb_agg(to_jsonb(o) ORDER BY project,key,host,unit),'[]') FROM outstanding o),
                'holds', (SELECT COALESCE(jsonb_agg(to_jsonb(h) ORDER BY project,key,host,unit),'[]') FROM held h)
            )::text"#;

/// Make the non-event part of the snapshot head an MVCC row lookup.
pub const SNAPSHOT_READ_REVISION: &str = r#"
CREATE TABLE keeper_snapshot_read_revision (
    singleton BOOLEAN PRIMARY KEY CHECK (singleton),
    revision BIGINT NOT NULL
);
INSERT INTO keeper_snapshot_read_revision VALUES (TRUE, 0);

CREATE FUNCTION keeper_advance_snapshot_read_revision() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $body$
DECLARE
    has_open_trains BOOLEAN;
BEGIN
    IF TG_OP = 'TRUNCATE' AND TG_TABLE_NAME = 'landing_trains' THEN
        EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.landing_trains
                       WHERE merged IS NULL AND abandoned = 0)', TG_TABLE_SCHEMA)
            INTO has_open_trains;
        IF NOT has_open_trains THEN
            RETURN NULL;
        END IF;
    END IF;
    EXECUTE format('UPDATE %I.keeper_snapshot_read_revision SET revision = revision + 1 WHERE singleton',
                   TG_TABLE_SCHEMA);
    RETURN NULL;
END;
$body$;
CREATE TRIGGER keeper_bump_snapshot_deployment AFTER INSERT OR UPDATE OR DELETE OR TRUNCATE
    ON keeper_deployment FOR EACH STATEMENT
    EXECUTE FUNCTION keeper_advance_snapshot_read_revision();
CREATE TRIGGER keeper_bump_snapshot_deployed_edges AFTER INSERT OR UPDATE OR DELETE OR TRUNCATE
    ON keeper_deployed_edges FOR EACH STATEMENT
    EXECUTE FUNCTION keeper_advance_snapshot_read_revision();
CREATE TRIGGER keeper_bump_snapshot_train_insert AFTER INSERT ON landing_trains FOR EACH ROW
    WHEN (NEW.merged IS NULL AND NEW.abandoned = 0)
    EXECUTE FUNCTION keeper_advance_snapshot_read_revision();
CREATE TRIGGER keeper_bump_snapshot_train_update AFTER UPDATE ON landing_trains FOR EACH ROW
    WHEN (
        (OLD.merged IS NULL AND OLD.abandoned = 0)
            <> (NEW.merged IS NULL AND NEW.abandoned = 0)
        OR (NEW.merged IS NULL AND NEW.abandoned = 0
            AND ROW(OLD.repo, OLD.pr, OLD.base, OLD.head, OLD.manifest)
                IS DISTINCT FROM ROW(NEW.repo, NEW.pr, NEW.base, NEW.head, NEW.manifest))
    )
    EXECUTE FUNCTION keeper_advance_snapshot_read_revision();
CREATE TRIGGER keeper_bump_snapshot_train_delete AFTER DELETE ON landing_trains FOR EACH ROW
    WHEN (OLD.merged IS NULL AND OLD.abandoned = 0)
    EXECUTE FUNCTION keeper_advance_snapshot_read_revision();
CREATE TRIGGER keeper_bump_snapshot_train_truncate BEFORE TRUNCATE ON landing_trains FOR EACH STATEMENT
    EXECUTE FUNCTION keeper_advance_snapshot_read_revision();
REVOKE ALL ON FUNCTION keeper_advance_snapshot_read_revision() FROM PUBLIC;
"#;
