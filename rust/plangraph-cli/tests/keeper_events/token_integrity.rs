use postgres::{Client, NoTls};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Output;

const MINTED: &str = "2026-01-01T00:00:00Z";
const REVOKED: &str = "2026-01-01T00:30:00Z";
const EXPIRES: &str = "2026-01-01T01:00:00Z";

struct TokenAudit {
    db: Client,
    schema: String,
    dir: tempfile::TempDir,
    dsn: String,
}

impl TokenAudit {
    /// Initialize a disposable schema through the same admin CLI used by the keeper.
    fn new() -> Option<Self> {
        let Ok(dsn) = std::env::var("PLANGRAPH_TEST_PG_DSN") else {
            eprintln!("SKIP token audit fixture: no PostgreSQL test DSN");
            return None;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut random = [0; 8];
        getrandom::fill(&mut random).unwrap();
        let schema = format!("token_audit_{:016x}", u64::from_ne_bytes(random));
        let config = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.path().join("keeper.json"))
            .unwrap();
        serde_json::to_writer(config, &json!({"pg_schema": schema})).unwrap();

        let mut fixture = Self {
            db: Client::connect(&dsn, NoTls).expect("connect to PostgreSQL fixture"),
            schema,
            dir,
            dsn,
        };
        let init = fixture.admin("init");
        assert!(
            init.status.success(),
            "{}",
            String::from_utf8_lossy(&init.stderr)
        );
        fixture
            .db
            .batch_execute(&format!("SET search_path TO {}", fixture.schema))
            .unwrap();
        Some(fixture)
    }

    /// Run a keeper admin command against this fixture's schema.
    fn admin(&self, action: &str) -> Output {
        crate::test_python::command()
            .env("PG_DSN", &self.dsn)
            .env("PG_KEEPER_BACKEND", "postgres")
            .args(["-m", "plangraph.keeper.cli", "--config"])
            .arg(self.dir.path().join("keeper.json"))
            .args(["admin", action])
            .output()
            .unwrap()
    }

    /// Seed a hash-chained fixture event using ASCII-only keys and values.
    fn event(&mut self, ts: &str, kind: &str, payload: Value) {
        let (seq, prev_hash) = self
            .db
            .query_opt(
                "SELECT seq, hash FROM events ORDER BY seq DESC LIMIT 1",
                &[],
            )
            .unwrap()
            .map_or((1, String::new()), |row| {
                (row.get::<_, i64>(0) + 1, row.get(1))
            });
        let mut event = json!({
            "ts": ts, "actor": "fixture", "role": "router", "model": null,
            "key": "demo:A", "type": kind, "payload": payload,
        });
        event.sort_all_objects();
        let hash = format!("{:x}", Sha256::digest(format!("{prev_hash}{event}")));
        self.db
            .execute(
                "INSERT INTO events(seq, ts, actor, role, key, type, payload, prev_hash, hash)
             VALUES($1, $2, 'fixture', 'router', 'demo:A', $3, $4, $5, $6)",
                &[&seq, &ts, &kind, &payload.to_string(), &prev_hash, &hash],
            )
            .unwrap();
    }

    /// Add token-cache rows, matching the fixture events except when a mutation is applied.
    fn restore_tokens(&mut self) {
        self.db.batch_execute("DELETE FROM run_tokens").unwrap();
        for (id, hash, role, created, revoked) in [
            (
                1_i64,
                "writer-fixture-hash",
                "writer",
                MINTED,
                Some(REVOKED),
            ),
            (2_i64, "reviewer-fixture-hash", "reviewer", REVOKED, None),
        ] {
            self.db
                .execute(
                    "INSERT INTO run_tokens(id, token_sha256, key, project, epoch, role, run_id,
                                        created_at, expires_at, revoked_at)
                 VALUES($1, $2, 'demo:A', 'demo', 1, $3, 'fixture', $4, $5, $6)",
                    &[&id, &hash, &role, &created, &EXPIRES, &revoked],
                )
                .unwrap();
        }
    }

    /// Check that a mutation is rejected with the expected token diagnostic.
    fn expect_problems(&self, code: &str, fields: &[&str]) {
        let output = self.admin("verify");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(2), "{stdout}");
        for field in fields {
            assert!(
                stdout
                    .lines()
                    .any(|line| line.contains(&format!("'code': '{code}'"))
                        && line.contains(&format!("'field': '{field}'"))),
                "{stdout}"
            );
        }
    }
}

impl Drop for TokenAudit {
    /// Remove the fixture namespace even if a test assertion fails.
    fn drop(&mut self) {
        let _ = self
            .db
            .batch_execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema));
    }
}

/// An empty keeper can verify even when its historical schema has no token table.
#[test]
fn keeper_verifies_postgres_without_token_table_or_events() {
    let Some(mut audit) = TokenAudit::new() else {
        return;
    };
    audit.db.batch_execute("DROP TABLE run_tokens").unwrap();
    let result = audit.admin("verify");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&result.stdout).trim(),
        "chain and cache integrity ok"
    );
}

/// Token verification compares the PostgreSQL cache with the hash-chained mint and revoke events.
#[test]
fn keeper_verifies_token_tampering_on_postgres() {
    let Some(mut audit) = TokenAudit::new() else {
        return;
    };
    audit
        .db
        .batch_execute("INSERT INTO items(key, project, id) VALUES('demo:A', 'demo', 'A')")
        .unwrap();
    audit.event(MINTED, "item_created", json!({}));
    audit.event(
        MINTED,
        "token_minted",
        json!({
            "token_id": 1, "role": "writer", "run_id": "fixture", "epoch": 1,
            "expires_at": EXPIRES, "token_sha256": "writer-fixture-hash",
        }),
    );
    audit.event(REVOKED, "released", json!({}));
    audit.event(
        REVOKED,
        "token_minted",
        json!({
            "token_id": 2, "role": "reviewer", "run_id": "fixture", "epoch": 1,
            "expires_at": EXPIRES, "token_sha256": "reviewer-fixture-hash",
        }),
    );
    audit.restore_tokens();
    let clean = audit.admin("verify");
    assert!(
        clean.status.success(),
        "{}",
        String::from_utf8_lossy(&clean.stdout)
    );

    for (sql, code, fields) in [
        ("UPDATE run_tokens SET revoked_at=NULL WHERE id=1", "token_mismatch", &["revoked"][..]),
        ("UPDATE run_tokens SET revoked_at='2001-01-01T00:00:00Z' WHERE id=1", "token_mismatch", &["revoked_at"]),
        ("UPDATE run_tokens SET key='demo:B' WHERE id=1", "token_mismatch", &["key"]),
        ("INSERT INTO run_tokens(id, token_sha256, key, project, epoch, role, run_id, created_at, expires_at)
          SELECT 3, 'forged-hash', key, project, epoch, role, 'forged-run', created_at, expires_at
          FROM run_tokens WHERE id=1", "token_extra", &["run_tokens"]),
        ("DELETE FROM run_tokens WHERE id=1", "token_missing", &["run_tokens"]),
        ("UPDATE run_tokens SET expires_at='2099-01-01T00:00:00Z' WHERE id=1", "token_mismatch", &["expires_at"]),
        ("UPDATE run_tokens SET created_at='2099-01-01T00:00:00Z', expires_at='2099-01-01T23:59:59Z' WHERE id=1",
         "token_mismatch", &["created_at", "expires_at"]),
        ("UPDATE run_tokens SET token_sha256='foreign-hash' WHERE id=1", "token_mismatch", &["token_sha256"]),
        ("UPDATE run_tokens SET expires_at='2026-01-01T23:00:00Z' WHERE id=2", "token_mismatch", &["expires_at"]),
    ] {
        audit.db.batch_execute(sql).unwrap();
        audit.expect_problems(code, fields);
        audit.restore_tokens();
    }

    audit.event(
        REVOKED,
        "token_minted",
        json!({
            "token_id": 3, "role": "writer", "run_id": "another-run", "epoch": 1,
        }),
    );
    audit.db.execute(
        "INSERT INTO run_tokens(id, token_sha256, key, project, epoch, role, run_id, created_at, expires_at)
         VALUES(3, 'unanchored-hash', 'demo:A', 'demo', 1, 'writer', 'another-run', $1, $2)",
        &[&REVOKED, &EXPIRES],
    ).unwrap();
    audit.expect_problems("token_mismatch", &["token_sha256"]);

    audit
        .db
        .batch_execute("ALTER TABLE run_tokens RENAME COLUMN revoked_at TO gone")
        .unwrap();
    let broken = audit.admin("verify");
    assert!(!broken.status.success());
    assert!(String::from_utf8_lossy(&broken.stderr).contains("UndefinedColumn"));
}
