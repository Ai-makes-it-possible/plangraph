//! Join the installation watch of a landing to the close of its items.
use super::watch::controller_state;
use chrono::{DateTime, Utc};
use pg_worker_core::run::{
    chain_record::{self, Install},
    record::valid_run_id,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

/// What the watch of the landings says about one item.
#[derive(Debug, PartialEq)]
pub(in crate::keeper_policy::refresh_preview) enum Verdict {
    /// No landing of the controller names the item: the plain merge-only rules apply.
    Unwatched,
    /// The watch has not proven the installation yet, or it failed.
    Wait(String),
    /// Every computer installed the merge and stayed healthy; the value is the proof to keep.
    Close(Value),
}

#[derive(Debug)]
struct Entry {
    run: String,
    state: String,
    reason: Option<String>,
    time: DateTime<Utc>,
    digest: Option<String>,
    /// Whether each computer's watch time ran to its end.
    proven: bool,
}

/// The latest install receipt of the controller for each item key.
#[derive(Debug, Default)]
pub(in crate::keeper_policy::refresh_preview) struct Index(BTreeMap<String, Entry>);

impl Index {
    /// Read the receipts of the runs under `state` that belong to the repository `slug`.
    /// A folder without runs holds no receipts; one that cannot be listed is an error.
    pub(in crate::keeper_policy::refresh_preview) fn read(
        state: &Path,
        slug: &str,
    ) -> std::io::Result<Self> {
        let mut rows = BTreeMap::<String, Entry>::new();
        let runs = match fs::read_dir(state.join("runs")) {
            Ok(runs) => runs,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self(rows)),
            Err(error) => return Err(error),
        };
        for run in runs
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|run| valid_run_id(run))
        {
            let Some(receipt) = chain_record::read::<Install>(state, &run).ok().flatten() else {
                continue;
            };
            let common = &receipt.common;
            if !common.repository.eq_ignore_ascii_case(slug) {
                continue;
            }
            let proven = !receipt.detail.entries.is_empty()
                && receipt
                    .detail
                    .entries
                    .iter()
                    .all(|row| row.watch_end > row.watch_start);
            for item in &common.items {
                if rows
                    .get(&item.key)
                    .is_some_and(|had| had.time >= common.time)
                {
                    continue;
                }
                rows.insert(
                    item.key.clone(),
                    Entry {
                        run: run.clone(),
                        state: common.state.clone(),
                        reason: common.reason.clone(),
                        time: common.time,
                        digest: receipt.detail.acceptance_digest.clone(),
                        proven,
                    },
                );
            }
        }
        Ok(Self(rows))
    }

    /// The keys of every item some receipt names.
    fn keys(&self) -> BTreeSet<String> {
        self.0.keys().cloned().collect()
    }

    /// Whether the item may close, must wait, or is not part of a watched landing.
    pub(in crate::keeper_policy::refresh_preview) fn verdict(&self, key: &str) -> Verdict {
        let Some(row) = self.0.get(key) else {
            return Verdict::Unwatched;
        };
        let closes = match row.state.as_str() {
            "installed" => row.proven,
            "no_install" => true,
            _ => false,
        };
        if !closes {
            let reason = row.reason.as_deref().unwrap_or("watch time outstanding");
            return Verdict::Wait(format!(
                "install_watch: {key} waits for run {} ({}): {reason}",
                row.run, row.state
            ));
        }
        Verdict::Close(json!({
            "version": 1,
            "run": row.run,
            "state": row.state,
            "acceptance_digest": row.digest,
            "observed_at": row.time,
        }))
    }
}

/// How long a pass reuses the receipts it read.
const FRESH: Duration = Duration::from_secs(30);

/// The file in the daemon's own state folder that keeps the keys of the last good read.
const SAVED: &str = "install-watch-keys";

/// The newest receipts, the keys of the last good read, when it ran and why it failed.
struct Cache {
    index: Option<Index>,
    keys: Option<BTreeSet<String>>,
    read_at: Option<Instant>,
    failure: Option<String>,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache {
    index: None,
    keys: None,
    read_at: None,
    failure: None,
});

/// Where the keys are saved; none when the daemon has no state folder.
fn saved_path() -> Option<PathBuf> {
    let dirs = std::env::var_os("STATE_DIRECTORY")?;
    let dir = std::env::split_paths(&dirs).next()?;
    (!dir.as_os_str().is_empty()).then(|| dir.join(SAVED))
}

/// Save one key per line, replacing the file in one step.
fn save_keys(path: &Path, keys: &BTreeSet<String>) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let temporary = path.with_extension("new");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    for key in keys {
        writeln!(file, "{key}")?;
    }
    file.sync_all()?;
    fs::rename(temporary, path)
}

/// The saved keys; none when no read ever succeeded here.
fn load_keys(path: &Path) -> Option<BTreeSet<String>> {
    let text = fs::read_to_string(path).ok()?;
    Some(
        text.lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

#[cfg(test)]
thread_local! {
    /// Receipts a test supplies in place of the controller's folder.
    pub(in crate::keeper_policy::refresh_preview) static FIXTURE: std::cell::RefCell<Option<Index>> =
        const { std::cell::RefCell::new(None) };
}

/// The verdict of the controller's current receipts for `key`. A computer on which the
/// controller was never set up has no watch. When the controller is set up but its receipts
/// cannot be read, the items of the last good read stay held (that read is saved, so a restart
/// keeps it) and, without such a read, every scheduled close is held, each with a visible reason.
pub(in crate::keeper_policy::refresh_preview) fn current(key: &str) -> Verdict {
    #[cfg(test)]
    if let Some(verdict) = FIXTURE.with(|rows| rows.borrow().as_ref().map(|i| i.verdict(key))) {
        return verdict;
    }
    let Ok(mut cache) = CACHE.lock() else {
        return Verdict::Unwatched;
    };
    if cache.read_at.is_none_or(|at| at.elapsed() > FRESH) {
        let read = controller_state(Instant::now() + Duration::from_secs(2)).and_then(|found| {
            found
                .map(|(state, slug)| {
                    Index::read(&state, &slug).map_err(|error| format!("receipts: {error}"))
                })
                .transpose()
        });
        match read {
            Ok(Some(index)) => {
                let keys = index.keys();
                if cache.keys.as_ref() != Some(&keys) {
                    if let Some(path) = saved_path() {
                        if let Err(error) = save_keys(&path, &keys) {
                            eprintln!("keeper: install_watch_keys_not_saved: {error}");
                        }
                    }
                    cache.keys = Some(keys);
                }
                cache.index = Some(index);
                cache.failure = None;
            }
            Ok(None) => {
                cache.index = None;
                cache.failure = None;
            }
            Err(reason) => {
                cache.index = None;
                if cache.keys.is_none() {
                    cache.keys = saved_path().and_then(|path| load_keys(&path));
                }
                cache.failure = Some(reason);
            }
        }
        cache.read_at = Some(Instant::now());
    }
    match (&cache.index, &cache.failure) {
        (_, Some(reason)) => unreadable(cache.keys.as_ref(), reason, key),
        (Some(index), None) => index.verdict(key),
        (None, None) => Verdict::Unwatched,
    }
}

/// The controller is set up but unreadable: hold the keys of the last good read, or every key
/// when there is none.
fn unreadable(last: Option<&BTreeSet<String>>, reason: &str, key: &str) -> Verdict {
    match last {
        Some(keys) if !keys.contains(key) => Verdict::Unwatched,
        Some(_) => Verdict::Wait(format!(
            "install_watch: {key} held, the controller's receipts are unreadable ({reason})"
        )),
        None => Verdict::Wait(format!(
            "install_watch: {key} held, the controller's receipts are unreadable and no \
             earlier read is saved ({reason})"
        )),
    }
}

#[cfg(test)]
pub(in crate::keeper_policy::refresh_preview) mod tests {
    use super::*;
    use chrono::TimeDelta;
    use pg_worker_core::run::chain_record::{Activation, Common, Item, Receipt, SCHEMA};

    pub(in crate::keeper_policy::refresh_preview) fn receipt(
        run: &str,
        key: &str,
        state: &str,
        minutes: i64,
        watched: bool,
    ) -> Receipt<Install> {
        let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let entries = watched
            .then(|| Activation {
                computer: "first".into(),
                contains_merge_commit: true,
                activation: "boot".into(),
                revision: "m".repeat(40),
                acceptance_digest: "digest".into(),
                answers: BTreeMap::new(),
                continuity: None,
                watch_start: start,
                watch_end: start + TimeDelta::hours(2),
            })
            .into_iter()
            .collect();
        Receipt {
            common: Common {
                schema: SCHEMA,
                batch_id: "fixture".into(),
                writer_run_id: run.into(),
                repository: "fixture/plangraph".into(),
                items: vec![Item {
                    key: key.into(),
                    revision: "rev1".into(),
                }],
                time: start + TimeDelta::minutes(minutes),
                attempt: 1,
                state: state.into(),
                reason: (state != "installed").then(|| "reason".into()),
            },
            detail: Install {
                entries,
                acceptance_digest: Some("digest".into()),
                failures: BTreeSet::new(),
            },
        }
    }

    pub(in crate::keeper_policy::refresh_preview) fn index(rows: &[Receipt<Install>]) -> Index {
        let state = tempfile::tempdir().unwrap();
        for row in rows {
            chain_record::write(state.path(), row).unwrap();
        }
        Index::read(state.path(), "Fixture/Plangraph").unwrap()
    }

    /// With a saved last good read, unreadable receipts hold only its keys, with a reason.
    #[test]
    fn unreadable_receipts_hold_the_saved_keys() {
        let keys = BTreeSet::from(["plangraph:A".to_owned()]);
        let held = unreadable(Some(&keys), "registry gone", "plangraph:A");
        assert!(matches!(held, Verdict::Wait(text) if text.contains("registry gone")));
        assert_eq!(
            unreadable(Some(&keys), "registry gone", "plangraph:B"),
            Verdict::Unwatched
        );
    }

    /// Without any saved read, unreadable receipts hold every close, with a reason.
    #[test]
    fn unreadable_receipts_without_a_saved_read_hold_everything() {
        let held = unreadable(None, "registry gone", "plangraph:ANY");
        assert!(
            matches!(held, Verdict::Wait(text) if text.contains("registry gone") && text.contains("no earlier read"))
        );
    }

    /// The last good keys survive a restart: saved by one process, loaded by the next.
    #[test]
    fn saved_keys_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SAVED);
        assert_eq!(load_keys(&path), None);
        let keys = BTreeSet::from(["plangraph:A".to_owned(), "plangraph:B".to_owned()]);
        save_keys(&path, &keys).unwrap();
        assert_eq!(load_keys(&path), Some(keys.clone()));
        save_keys(&path, &BTreeSet::new()).unwrap();
        assert_eq!(load_keys(&path), Some(BTreeSet::new()));
    }

    /// A receipt folder that cannot be listed is an error; a missing one holds no receipts.
    #[test]
    fn unlistable_receipt_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Index::read(dir.path(), "a/b").unwrap().0.is_empty());
        fs::write(dir.path().join("runs"), "not a folder").unwrap();
        assert!(Index::read(dir.path(), "a/b").is_err());
    }

    /// An item no landing of the controller names keeps the old rules.
    #[test]
    fn unnamed_item_is_unwatched() {
        let rows = index(&[receipt("run-a", "plangraph:A", "installed", 0, true)]);
        assert_eq!(rows.verdict("plangraph:OTHER"), Verdict::Unwatched);
    }

    /// A merge whose watch is pending or failed does not close.
    #[test]
    fn pending_and_failed_watches_wait() {
        let rows = index(&[
            receipt("run-a", "plangraph:A", "pending", 0, false),
            receipt("run-b", "plangraph:B", "failed", 0, true),
        ]);
        for key in ["plangraph:A", "plangraph:B"] {
            assert!(matches!(rows.verdict(key), Verdict::Wait(text) if text.contains(key)));
        }
    }

    /// An installed receipt without a finished watch of every computer is no proof.
    #[test]
    fn installed_without_watch_time_waits() {
        let rows = index(&[receipt("run-a", "plangraph:A", "installed", 0, false)]);
        assert!(matches!(rows.verdict("plangraph:A"), Verdict::Wait(_)));
    }

    /// The proof names the run and the landing digest; a verified empty scope closes too.
    #[test]
    fn installed_and_empty_scope_close_with_proof() {
        let rows = index(&[
            receipt("run-a", "plangraph:A", "installed", 0, true),
            receipt("run-b", "plangraph:B", "no_install", 0, false),
        ]);
        let Verdict::Close(proof) = rows.verdict("plangraph:A") else {
            panic!("installed watch must close");
        };
        assert_eq!(proof["run"], "run-a");
        assert_eq!(proof["acceptance_digest"], "digest");
        assert!(matches!(rows.verdict("plangraph:B"), Verdict::Close(_)));
    }

    /// The newest receipt of an item decides; a receipt of another repository counts for nothing.
    #[test]
    fn newest_receipt_wins_and_foreign_receipts_are_ignored() {
        let mut foreign = receipt("run-c", "plangraph:C", "installed", 0, true);
        foreign.common.repository = "other/plangraph".into();
        let rows = index(&[
            receipt("run-a", "plangraph:A", "installed", 0, true),
            receipt("run-b", "plangraph:A", "failed", 5, true),
            foreign,
        ]);
        assert!(matches!(rows.verdict("plangraph:A"), Verdict::Wait(_)));
        assert_eq!(rows.verdict("plangraph:C"), Verdict::Unwatched);
    }
}
