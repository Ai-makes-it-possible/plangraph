//! PostgreSQL store shared by every configured work host.

use super::{discover, head, now, CopyState, WorkCopy};
use postgres::{Client, Config, GenericClient, NoTls};
use serde_json::Value;
use std::{collections::BTreeMap, env, io, path::Path, time::Duration};

const DSN: &str = "PLANGRAPH_WORK_COPY_DSN";
const TABLE: &str = "plangraph_work_copies";

pub struct Registry(Client);

impl Registry {
    /// Open the fleet registry if this installation is configured to use it.
    pub fn configured() -> io::Result<Option<Self>> {
        match env::var(DSN) {
            Ok(value) => Self::connect(&value).map(Some),
            Err(env::VarError::NotPresent) => Ok(None),
            Err(env::VarError::NotUnicode(_)) => {
                Err(io::Error::other("invalid work-copy registry DSN"))
            }
        }
    }

    /// Connect with bounded database lock waits and initialize the shared table.
    pub fn connect(dsn: &str) -> io::Result<Self> {
        let mut config: Config = dsn
            .parse()
            .map_err(|_| io::Error::other("invalid work-copy registry DSN"))?;
        config.connect_timeout(Duration::from_secs(5));
        let mut client = config
            .connect(NoTls)
            .map_err(|_| io::Error::other("work-copy registry connection failed"))?;
        client
            .batch_execute("SET lock_timeout = '5s'; SET statement_timeout = '10s'")
            .map_err(db)?;
        if !client
            .query_one("SELECT to_regclass($1) IS NOT NULL", &[&TABLE])
            .map_err(db)?
            .get::<_, bool>(0)
        {
            let mut tx = client.transaction().map_err(db)?;
            lock(&mut tx, "")?;
            tx.batch_execute(
                "CREATE TABLE IF NOT EXISTS plangraph_work_copies (
                    host text NOT NULL, path text NOT NULL, record jsonb NOT NULL,
                    PRIMARY KEY (host, path)
                 );
                 CREATE INDEX IF NOT EXISTS plangraph_work_copies_run
                 ON plangraph_work_copies ((record->>'run_id'))",
            )
            .map_err(db)?;
            tx.commit().map_err(db)?;
        }
        Ok(Self(client))
    }

    /// List current and historical rows from every participating host.
    pub fn list(&mut self) -> io::Result<Vec<WorkCopy>> {
        read(
            &mut self.0,
            "SELECT record FROM plangraph_work_copies ORDER BY host, path",
            &[],
        )
    }

    /// List one host's current and historical copies for disk hygiene.
    pub fn local_copies(&mut self, host: &str) -> io::Result<Vec<WorkCopy>> {
        read(
            &mut self.0,
            "SELECT record FROM plangraph_work_copies WHERE host = $1 ORDER BY path",
            &[&host],
        )
    }

    /// Find usable run checkout records across the fleet.
    pub fn run_copies(&mut self, id: &str) -> io::Result<Vec<WorkCopy>> {
        read(
            &mut self.0,
            "SELECT record FROM plangraph_work_copies
              WHERE record->>'run_id' = $1 AND record->>'kind' = 'runs'
                AND record->>'state' IN ('live', 'ended', 'merged')
                AND record->>'present' = 'true'
              ORDER BY (record->>'last_use')::bigint DESC, host, path",
            &[&id],
        )
    }

    /// Record creation under the same host lock as scans and removal.
    pub(super) fn created<T>(
        &mut self,
        mut row: WorkCopy,
        operation: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<T> {
        let mut tx = self.0.transaction().map_err(db)?;
        lock(&mut tx, &row.host)?;
        if get(&mut tx, &row.host, &row.path)?.is_some_and(|prior| prior.present)
            && row.path.join(".git").symlink_metadata().is_ok()
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "registered checkout already exists",
            ));
        }
        let result = operation();
        if result.is_ok() || row.path.join(".git").symlink_metadata().is_ok() {
            row.head = head(&row.path).ok();
            row.creation_head = row.head.clone();
            if result.is_err() || row.head.is_none() {
                row.state = CopyState::Orphan;
            }
            put(&mut tx, &row)?;
        }
        tx.commit().map_err(db)?;
        result
    }

    /// Refresh a known row while holding the per-host mutation lock.
    pub(super) fn observe(&mut self, host: &str, path: &Path, state: CopyState) -> io::Result<()> {
        let mut tx = self.0.transaction().map_err(db)?;
        lock(&mut tx, host)?;
        if let Some(mut row) = get(&mut tx, host, path)? {
            row.head = match head(path) {
                Ok(head) => Some(head),
                // An owner can finish disposing of an incomplete clone before it acquires HEAD.
                Err(_) if state == CopyState::Ended => row.head,
                Err(error) => return Err(error),
            };
            row.present = true;
            row.state = state;
            row.last_use = now();
            put(&mut tx, &row)?;
        }
        tx.commit().map_err(db)
    }

    /// Mark intentional removals separately from disappearances discovered by scans.
    pub(super) fn removed<T>(
        &mut self,
        host: &str,
        path: &Path,
        operation: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<T> {
        let mut tx = self.0.transaction().map_err(db)?;
        lock(&mut tx, host)?;
        let result = operation()?;
        if let Some(mut row) = get(&mut tx, host, path)? {
            row.present = false;
            if row.state == CopyState::Live {
                row.state = CopyState::Ended;
            }
            row.size_bytes = 0;
            row.last_use = now();
            put(&mut tx, &row)?;
        }
        tx.commit().map_err(db)?;
        Ok(result)
    }

    /// Delete only if the fresh registry row still authorizes scheduled cleanup.
    pub(super) fn reap_ended<T>(
        &mut self,
        host: &str,
        path: &Path,
        operation: impl FnOnce(&WorkCopy) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut tx = self.0.transaction().map_err(db)?;
        lock(&mut tx, host)?;
        let mut row = get(&mut tx, host, path)?
            .filter(|row| row.present && matches!(row.state, CopyState::Ended | CopyState::Merged))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "checkout is no longer eligible for cleanup",
                )
            })?;
        let result = operation(&row)?;
        row.present = false;
        row.size_bytes = 0;
        put(&mut tx, &row)?;
        tx.commit().map_err(db)?;
        Ok(result)
    }

    /// Record discovered and vanished copies, and refresh the head and size of known copies.
    pub fn reconcile(
        &mut self,
        host: &str,
        roots: &[impl AsRef<Path>],
    ) -> io::Result<Vec<WorkCopy>> {
        let roots: Vec<_> = roots
            .iter()
            .map(|root| {
                root.as_ref()
                    .canonicalize()
                    .map(|path| crate::workspace_launch::git_worktree_path(&path))
            })
            .collect::<io::Result<_>>()?;
        let mut discovered = BTreeMap::new();
        for root in &roots {
            for row in discover(root, host)? {
                discovered.insert(row.path.clone(), row);
            }
        }
        let mut tx = self.0.transaction().map_err(db)?;
        lock(&mut tx, host)?;
        let mut known: BTreeMap<_, _> = read(
            &mut tx,
            "SELECT record FROM plangraph_work_copies WHERE host = $1",
            &[&host],
        )?
        .into_iter()
        .map(|row| (row.path.clone(), row))
        .collect();
        let mut changes = Vec::new();
        for mut row in discovered.into_values() {
            if !row.path.join(".git").try_exists()? {
                continue;
            }
            match known.remove(&row.path) {
                Some(prior) if prior.present => {
                    row = WorkCopy {
                        // A registered checkout can advance after discovery. Read its head
                        // under the mutation lock so the scan cannot overwrite a newer observation.
                        head: head(&row.path).ok().or(prior.head),
                        size_bytes: row.size_bytes,
                        ..prior
                    };
                }
                _ => changes.push(row.clone()),
            }
            put(&mut tx, &row)?;
        }
        for mut row in known
            .into_values()
            .filter(|row| row.present && roots.iter().any(|root| row.path.starts_with(root)))
        {
            match row.path.join(".git").symlink_metadata() {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    row.present = false;
                    row.state = CopyState::Orphan;
                    row.size_bytes = 0;
                    put(&mut tx, &row)?;
                    changes.push(row);
                }
                Err(error) => return Err(error),
            }
        }
        tx.commit().map_err(db)?;
        Ok(changes)
    }
}

/// Queue behind a host's filesystem operation without timing out ordinary SQL elsewhere.
fn lock(tx: &mut postgres::Transaction<'_>, host: &str) -> io::Result<()> {
    let timeouts = tx
        .query_one(
            "SELECT current_setting('lock_timeout'), current_setting('statement_timeout')",
            &[],
        )
        .map_err(db)?;
    let lock_timeout: &str = timeouts.get(0);
    let statement_timeout: &str = timeouts.get(1);
    tx.batch_execute("SET LOCAL lock_timeout = 0; SET LOCAL statement_timeout = 0")
        .map_err(db)?;
    tx.query_one(
        "SELECT pg_advisory_xact_lock(hashtextextended('plangraph_work_copies:' || $1, 0))",
        &[&host],
    )
    .map_err(db)?;
    tx.query_one(
        "SELECT set_config('lock_timeout', $1, true), set_config('statement_timeout', $2, true)",
        &[&lock_timeout, &statement_timeout],
    )
    .map_err(db)?;
    Ok(())
}

/// Read rows using typed checkout metadata.
fn read(
    client: &mut impl GenericClient,
    query: &str,
    params: &[&(dyn postgres::types::ToSql + Sync)],
) -> io::Result<Vec<WorkCopy>> {
    client
        .query(query, params)
        .map_err(db)?
        .into_iter()
        .map(|row| serde_json::from_value(row.get::<_, Value>(0)).map_err(io::Error::from))
        .collect()
}

/// Resolve one host-local path using the table key.
fn get(client: &mut impl GenericClient, host: &str, path: &Path) -> io::Result<Option<WorkCopy>> {
    let path = path
        .to_str()
        .ok_or_else(|| io::Error::other("non-UTF-8 work-copy path"))?;
    Ok(read(
        client,
        "SELECT record FROM plangraph_work_copies WHERE host = $1 AND path = $2",
        &[&host, &path],
    )?
    .pop())
}

/// Write a complete record atomically.
fn put(client: &mut impl GenericClient, row: &WorkCopy) -> io::Result<()> {
    let path = row
        .path
        .to_str()
        .ok_or_else(|| io::Error::other("non-UTF-8 work-copy path"))?;
    let value = serde_json::to_value(row)?;
    client
        .execute(
            "INSERT INTO plangraph_work_copies (host, path, record) VALUES ($1, $2, $3)
         ON CONFLICT (host, path) DO UPDATE SET record = EXCLUDED.record",
            &[&row.host, &path, &value],
        )
        .map_err(db)?;
    Ok(())
}

/// Report SQLSTATE without printing connection data or user-supplied SQL parameters.
fn db(error: postgres::Error) -> io::Error {
    match error.code() {
        Some(code) => io::Error::other(format!("work-copy registry SQLSTATE {}", code.code())),
        None => io::Error::other("work-copy registry database operation failed"),
    }
}

/// Select the explicit registry fixture DSN or the shared CI test database.
#[cfg(test)]
pub(super) fn registry_test_dsn() -> Option<String> {
    std::env::var("PLANGRAPH_TEST_WORK_COPY_DSN")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(crate::test_postgres::authorized_dsn)
}

/// A second connection waits for a host mutation even after its regular SQL timeouts.
#[test]
fn alpha_regression_registry_waits_past_sql_timeouts_for_checkout_lock() {
    let Some(dsn) = registry_test_dsn() else {
        eprintln!("SKIP work-copy lock fixture: test DSN is unset");
        return;
    };
    let host = crate::run::record::new_run_id();
    let mut first = Registry::connect(&dsn).unwrap();
    let mut second = Registry::connect(&dsn).unwrap();
    second
        .0
        .batch_execute("SET lock_timeout = '25ms'; SET statement_timeout = '50ms'")
        .unwrap();
    let mut tx = first.0.transaction().unwrap();
    lock(&mut tx, &host).unwrap();
    std::thread::scope(|scope| {
        let (started, waiting) = std::sync::mpsc::channel();
        let (done, result) = std::sync::mpsc::channel();
        let host = &host;
        scope.spawn(move || {
            started.send(()).unwrap();
            done.send(second.observe(host, Path::new("unused"), CopyState::Ended))
                .unwrap();
        });
        waiting.recv().unwrap();
        let early = result.recv_timeout(Duration::from_millis(200));
        tx.commit().unwrap();
        assert!(
            matches!(early, Err(std::sync::mpsc::RecvTimeoutError::Timeout)),
            "{early:?}"
        );
        result
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
    });
}
