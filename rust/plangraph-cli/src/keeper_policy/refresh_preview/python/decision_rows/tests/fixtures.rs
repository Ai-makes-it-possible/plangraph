//! Postgres and Git fixtures for native ledger tests.
use super::*;

/// Create an isolated protected main and its filesystem-only origin.
pub(super) fn repositories(root: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let repo = root.join("repo");
    let remote = root.join("remote.git");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&remote).unwrap();
    for (directory, args) in [
        (&repo, vec!["init", "-qb", "main"]),
        (&remote, vec!["init", "-q", "--bare"]),
        (&repo, vec!["remote", "add", "origin", "../remote.git"]),
    ] {
        assert!(pg_worker_core::git_test_support::command(directory)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    (repo, remote)
}

pub(super) struct Schema {
    pub(super) admin: postgres::Client,
    pub(super) name: String,
}

impl Drop for Schema {
    /// Isolate repeated runs against a persistent test database.
    fn drop(&mut self) {
        if let Err(error) = self.drop_schema() {
            eprintln!(
                "Keeper test could not drop schema {} within its lock budget: {}",
                self.name,
                error
                    .as_db_error()
                    .map_or("database connection failed", |e| e.message())
            );
            if !std::thread::panicking() {
                panic!("Keeper test schema cleanup failed");
            }
        }
    }
}

impl Schema {
    /// Bound cleanup when an unwinding test still has a schema transaction open.
    fn drop_schema(&mut self) -> std::result::Result<(), postgres::Error> {
        self.admin.batch_execute(&format!(
            "SET LOCAL lock_timeout = '2s'; DROP SCHEMA {} CASCADE",
            self.name
        ))
    }
}

/// A held table lock fails cleanup before the fixture's independent statement deadline.
#[test]
fn schema_cleanup_reports_a_held_lock() {
    let Some(_py) = interpreter(module_path!(), "schema_cleanup_reports_a_held_lock") else {
        return;
    };
    let Ok(dsn) = std::env::var("PG_DSN") else {
        return;
    };
    let connect = || postgres::Client::connect(&dsn, postgres::NoTls).unwrap();
    let (mut admin, mut holder) = (connect(), connect());
    let pid: i32 = admin
        .query_one("SELECT pg_backend_pid()", &[])
        .unwrap()
        .get(0);
    let name = format!("ledger_cleanup_{pid}");
    admin
        .batch_execute(&format!(
            "SET statement_timeout = '5s'; CREATE SCHEMA {name}; CREATE TABLE {name}.held (id int)"
        ))
        .unwrap();
    let mut schema = Schema { admin, name };
    let mut transaction = holder.transaction().unwrap();
    transaction
        .batch_execute(&format!("SELECT * FROM {}.held", schema.name))
        .unwrap();
    let result = schema.drop_schema();
    transaction.rollback().unwrap();
    assert_eq!(
        result.unwrap_err().code(),
        Some(&postgres::error::SqlState::LOCK_NOT_AVAILABLE),
    );
}

/// Set up a local remote and return the exact commit holding the supplied log bytes.
pub(super) fn commit(repo: &Path, body: &str) -> String {
    fs::create_dir_all(repo.join(DECISIONS_LOG).parent().unwrap()).unwrap();
    fs::write(repo.join(DECISIONS_LOG), body).unwrap();
    for args in [
        &["add", DECISIONS_LOG][..],
        &["commit", "-qm", "fixture row"],
        &["push", "-q", "origin", "main"],
    ] {
        assert!(pg_worker_core::git_test_support::command(repo)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    crate::land::git::out(repo, &["rev-parse", "HEAD"]).unwrap()
}

/// Stage in line order and close via the production import handler.
pub(super) fn publish(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    head: &str,
    log: &str,
) -> Result<Value> {
    let hash = digest(log.as_bytes());
    let parts = log.split_inclusive('\n').count();
    for (index, line) in log.split_inclusive('\n').enumerate() {
        send(
            py,
            store,
            principal,
            "decision_import",
            json!({
                "blob_sha256":hash,"part":index+1,"parts":parts,"content":line
            }),
        )?;
    }
    send(
        py,
        store,
        principal,
        "decision_import",
        json!({"blob_sha256":hash,"parts":parts,
        "commit_sha":head,"next_id":9001}),
    )
}
