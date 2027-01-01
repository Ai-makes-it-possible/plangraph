//! Join the installation watch of a landing to the close of its items.
use super::watch::controller_state;
use chrono::{DateTime, Utc};
use pg_worker_core::run::{
    chain_record::{self, Install, LandingQueue},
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
    repository: String,
    /// The commit the landing merged, when the run's landing receipt names it.
    commit: Option<String>,
}

/// The latest install receipt of the controller for each item key.
#[derive(Debug, Default)]
pub(in crate::keeper_policy::refresh_preview) struct Index(
    BTreeMap<String, Entry>,
    /// Whether the controller's `runs` folder was missing.
    bool,
);

impl Index {
    /// Read the receipts of the runs under `state` that belong to the repository `slug`.
    /// A folder without runs holds no receipts; one that cannot be listed is an error, and so is
    /// a run entry or an install receipt that cannot be read: an unreadable receipt may be the
    /// newest one, so no older receipt may stand in for it.
    pub(in crate::keeper_policy::refresh_preview) fn read(
        state: &Path,
        slug: &str,
    ) -> std::io::Result<Self> {
        let mut rows = BTreeMap::<String, Entry>::new();
        let runs = match fs::read_dir(state.join("runs")) {
            Ok(runs) => runs,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self(rows, true))
            }
            Err(error) => return Err(error),
        };
        for entry in runs {
            let Ok(run) = entry?.file_name().into_string() else {
                continue;
            };
            if !valid_run_id(&run) {
                continue;
            }
            let Some(receipt) = chain_record::read::<Install>(state, &run)
                .map_err(|error| std::io::Error::other(format!("run {run}: {error}")))?
            else {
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
            // The merge the run landed; a landing receipt that cannot be read is an error too,
            // since a missing commit would hide a later fault of this close.
            let commit = chain_record::read::<LandingQueue>(state, &run)
                .map_err(|error| std::io::Error::other(format!("run {run} landing: {error}")))?
                .and_then(|queued| queued.detail.landing.merge_commit);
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
                        repository: common.repository.clone(),
                        commit: commit.clone(),
                    },
                );
            }
        }
        Ok(Self(rows, false))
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
            "repository": row.repository,
            "merge_commit": row.commit,
        }))
    }

    /// The failed receipt that now contradicts a close made on `proof`: the newest receipt of
    /// the item is `failed` for the same repository and the same merge commit.
    fn fault(&self, key: &str, proof: &Value) -> Option<Value> {
        let row = self.0.get(key)?;
        let same = proof["repository"]
            .as_str()
            .is_some_and(|slug| slug.eq_ignore_ascii_case(&row.repository));
        // The same merge: by its commit, or, when the proof knows no commit, by the run whose
        // receipt it was made from (a later failure of that very watch rewrites that receipt).
        let commit = proof["merge_commit"]
            .as_str()
            .filter(|text| !text.is_empty());
        let run = proof["run"].as_str().filter(|text| !text.is_empty());
        let merge = match commit {
            Some(commit) => row.commit.as_deref() == Some(commit),
            None => run == Some(row.run.as_str()),
        };
        (same && merge && row.state == "failed").then(|| {
            json!({
                "run": row.run,
                "state": row.state,
                "reason": row.reason,
                "observed_at": row.time,
                "repository": row.repository,
                "merge_commit": row.commit,
                "acceptance_digest": row.digest,
            })
        })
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
    /// The keys the saved file holds; a failed save leaves it behind `keys` and is tried again.
    saved: Option<BTreeSet<String>>,
    read_at: Option<Instant>,
    failure: Option<String>,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache::EMPTY);

impl Cache {
    const EMPTY: Cache = Cache {
        index: None,
        keys: None,
        saved: None,
        read_at: None,
        failure: None,
    };

    /// The verdict for `key` from the held receipts: readable ones speak, unreadable ones hold.
    fn verdict(&self, key: &str) -> Verdict {
        match (&self.index, &self.failure) {
            (_, Some(reason)) => unreadable(self.keys.as_ref(), reason, key),
            (Some(index), None) => index.verdict(key),
            (None, None) => Verdict::Unwatched,
        }
    }

    /// Read again when the held receipts are older than `FRESH` or were forgotten.
    fn refresh(
        &mut self,
        path: Option<&Path>,
        read: impl FnOnce() -> Result<Option<Index>, String>,
    ) {
        if !self.read_at.is_none_or(|at| at.elapsed() > FRESH) {
            return;
        }
        // A controller whose receipts folder vanished is no empty controller once it had items:
        // those items stay held, and the empty read does not replace the saved keys.
        let read = read().and_then(|found| match found {
            Some(index) if index.1 => {
                let last = self.keys.clone().or_else(|| path.and_then(load_keys));
                if last.is_some_and(|keys| !keys.is_empty()) {
                    Err("receipts: the receipts folder is missing".to_owned())
                } else {
                    Ok(Some(index))
                }
            }
            other => Ok(other),
        });
        match read {
            Ok(Some(index)) => {
                let keys = index.keys();
                if self.saved.as_ref() != Some(&keys) {
                    if let Some(path) = path {
                        match save_keys(path, &keys) {
                            Ok(()) => self.saved = Some(keys.clone()),
                            Err(error) => {
                                eprintln!("keeper: install_watch_keys_not_saved: {error}")
                            }
                        }
                    }
                }
                self.keys = Some(keys);
                self.index = Some(index);
                self.failure = None;
            }
            Ok(None) => {
                self.index = None;
                self.failure = None;
            }
            Err(reason) => {
                self.index = None;
                if self.keys.is_none() {
                    self.keys = path.and_then(load_keys);
                }
                self.failure = Some(reason);
            }
        }
        self.read_at = Some(Instant::now());
    }
}

/// Drop the held receipts: the next verdict reads them again. A pass calls it after the watch
/// tick rewrote the receipts, so no verdict from before the tick survives it.
pub(in crate::keeper_policy::refresh_preview) fn forget() {
    CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .read_at = None;
}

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
    refreshed(|cache| cache.verdict(key)).unwrap_or(Verdict::Unwatched)
}

/// The failed receipt that contradicts the close `proof` of `key`, if the readable receipts
/// hold one. Unreadable receipts say nothing.
pub(in crate::keeper_policy::refresh_preview) fn fault(key: &str, proof: &Value) -> Option<Value> {
    #[cfg(test)]
    if let Some(found) = FIXTURE.with(|rows| rows.borrow().as_ref().map(|i| i.fault(key, proof))) {
        return found;
    }
    refreshed(|cache| match (&cache.index, &cache.failure) {
        (Some(index), None) => index.fault(key, proof),
        _ => None,
    })
    .flatten()
}

/// Read the receipts again when the held ones are stale, then look at them.
fn refreshed<R>(look: impl FnOnce(&Cache) -> R) -> Option<R> {
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.refresh(saved_path().as_deref(), || {
        controller_state(Instant::now() + Duration::from_secs(2)).and_then(|found| {
            found
                .map(|(state, slug)| {
                    Index::read(&state, &slug).map_err(|error| format!("receipts: {error}"))
                })
                .transpose()
        })
    });
    Some(look(&cache))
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
    use pg_worker_core::run::chain_record::{Activation, Common, Item, Landing, Receipt, SCHEMA};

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

    /// Receipts plus a landing receipt that names `commit` as the merge of each run.
    fn index_merged(rows: &[Receipt<Install>], commit: &str) -> Index {
        let state = tempfile::tempdir().unwrap();
        for row in rows {
            chain_record::write(state.path(), row).unwrap();
            let queued = Receipt {
                common: Common {
                    state: "merged".into(),
                    reason: None,
                    ..row.common.clone()
                },
                detail: LandingQueue {
                    landing: Landing {
                        number: 7,
                        reviewed_head: "a".repeat(40),
                        merge_run_id: Some("run-merge".into()),
                        merge_commit: Some(commit.into()),
                        merge_time: Some(row.common.time),
                        since: row.common.time,
                    },
                },
            };
            chain_record::write(state.path(), &queued).unwrap();
        }
        Index::read(state.path(), "Fixture/Plangraph").unwrap()
    }

    /// A failed receipt of the same repository and merge commit contradicts the close; nothing
    /// else does.
    #[test]
    fn only_a_failed_receipt_of_the_same_merge_commit_is_a_fault() {
        let commit = "c".repeat(40);
        let proof = json!({"repository": "fixture/plangraph", "merge_commit": commit});
        let failed = index_merged(
            &[receipt("run-a", "plangraph:A", "failed", 0, true)],
            &commit,
        );
        let found = failed.fault("plangraph:A", &proof).unwrap();
        assert_eq!(found["run"], "run-a");
        assert_eq!(found["state"], "failed");
        assert_eq!(found["merge_commit"], json!(commit));
        assert_eq!(failed.fault("plangraph:B", &proof), None);
        let other_commit =
            json!({"repository": "fixture/plangraph", "merge_commit": "d".repeat(40)});
        assert_eq!(failed.fault("plangraph:A", &other_commit), None);
        let other_repository = json!({"repository": "other/plangraph", "merge_commit": commit});
        assert_eq!(failed.fault("plangraph:A", &other_repository), None);
        let no_commit = json!({"repository": "fixture/plangraph", "merge_commit": null});
        assert_eq!(failed.fault("plangraph:A", &no_commit), None);
        // A close proved while its landing receipt named no commit is judged by its run.
        let unmerged = index(&[receipt("run-a", "plangraph:A", "failed", 0, true)]);
        let by_run = |run: &str| json!({"repository": "fixture/plangraph", "merge_commit": null, "run": run});
        assert_eq!(
            unmerged.fault("plangraph:A", &by_run("run-a")).unwrap()["run"],
            "run-a"
        );
        assert_eq!(unmerged.fault("plangraph:A", &by_run("run-z")), None);
        let healthy = index_merged(
            &[receipt("run-a", "plangraph:A", "installed", 0, true)],
            &commit,
        );
        assert_eq!(healthy.fault("plangraph:A", &proof), None);
    }

    /// The close proof names the repository and the merge commit the fault is judged against.
    #[test]
    fn close_proof_names_repository_and_merge_commit() {
        let commit = "c".repeat(40);
        let rows = index_merged(
            &[receipt("run-a", "plangraph:A", "installed", 0, true)],
            &commit,
        );
        let Verdict::Close(proof) = rows.verdict("plangraph:A") else {
            panic!("an installed watch closes");
        };
        assert_eq!(proof["repository"], "fixture/plangraph");
        assert_eq!(proof["merge_commit"], json!(commit));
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

    /// An install receipt that cannot be read is an error, never a missing one: an older receipt
    /// of the same item must not stand in for the newest.
    #[test]
    fn an_unreadable_receipt_is_an_error_not_an_absence() {
        let state = tempfile::tempdir().unwrap();
        chain_record::write(
            state.path(),
            &receipt("run-a", "plangraph:A", "installed", 0, true),
        )
        .unwrap();
        assert!(Index::read(state.path(), "Fixture/Plangraph").is_ok());
        let broken = state.path().join("runs/run-b/chain");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("install.json"), "{not json").unwrap();
        let error = Index::read(state.path(), "Fixture/Plangraph").unwrap_err();
        assert!(error.to_string().contains("run-b"), "{error}");
    }

    fn pending_index() -> Index {
        index(&[receipt("run-a", "plangraph:A", "pending", 0, false)])
    }

    fn installed_index() -> Index {
        index(&[receipt("run-a", "plangraph:A", "installed", 0, true)])
    }

    /// A landing receipt that cannot be read is an error as well: its commit may be the one a
    /// later fault is judged against.
    #[test]
    fn an_unreadable_landing_receipt_is_an_error() {
        let state = tempfile::tempdir().unwrap();
        chain_record::write(
            state.path(),
            &receipt("run-a", "plangraph:A", "installed", 0, true),
        )
        .unwrap();
        fs::write(
            state.path().join("runs/run-a/chain/landing-queue.json"),
            "{not json",
        )
        .unwrap();
        let error = Index::read(state.path(), "Fixture/Plangraph").unwrap_err();
        assert!(error.to_string().contains("landing"), "{error}");
    }

    /// A vanished receipts folder holds the items of the last good read and keeps its keys; a
    /// controller that never had items stays empty.
    #[test]
    fn a_missing_receipts_folder_holds_the_known_items() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SAVED);
        let missing = || {
            Index::read(&dir.path().join("none"), "Fixture/Plangraph")
                .map(Some)
                .map_err(|e| e.to_string())
        };
        let mut fresh = Cache::EMPTY;
        fresh.refresh(Some(&path), missing);
        assert_eq!(fresh.verdict("plangraph:A"), Verdict::Unwatched);
        let mut cache = Cache::EMPTY;
        cache.refresh(Some(&path), || Ok(Some(installed_index())));
        cache.read_at = None;
        cache.refresh(Some(&path), missing);
        assert!(
            matches!(cache.verdict("plangraph:A"), Verdict::Wait(text) if text.contains("missing"))
        );
        assert_eq!(
            load_keys(&path),
            Some(BTreeSet::from(["plangraph:A".to_owned()]))
        );
        let mut restarted = Cache::EMPTY;
        restarted.refresh(Some(&path), missing);
        assert!(matches!(restarted.verdict("plangraph:A"), Verdict::Wait(_)));
    }

    /// A pass that forgets the held receipts reads the tick's rewrite, not an older proof.
    #[test]
    fn a_forgotten_cache_does_not_keep_a_withdrawn_proof() {
        let mut cache = Cache::EMPTY;
        cache.refresh(None, || Ok(Some(installed_index())));
        assert!(matches!(cache.verdict("plangraph:A"), Verdict::Close(_)));
        cache.refresh(None, || Ok(Some(pending_index())));
        assert!(
            matches!(cache.verdict("plangraph:A"), Verdict::Close(_)),
            "a fresh read is reused"
        );
        cache.read_at = None;
        cache.refresh(None, || Ok(Some(pending_index())));
        assert!(matches!(cache.verdict("plangraph:A"), Verdict::Wait(_)));
    }

    /// The process's own cache is dropped by `forget`, which the pass calls after the watch tick.
    #[test]
    fn forget_drops_the_process_cache() {
        let held = || {
            CACHE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        held().read_at = Some(Instant::now());
        forget();
        assert!(held().read_at.is_none());
    }

    /// A save that failed is tried again on the next read of the same keys.
    #[test]
    fn a_failed_save_of_the_keys_is_retried() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join(SAVED);
        let mut cache = Cache::EMPTY;
        cache.refresh(Some(&path), || Ok(Some(installed_index())));
        assert_eq!(load_keys(&path), None);
        assert_eq!(cache.saved, None);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        cache.read_at = None;
        cache.refresh(Some(&path), || Ok(Some(installed_index())));
        assert_eq!(
            load_keys(&path),
            Some(BTreeSet::from(["plangraph:A".to_owned()]))
        );
        assert_eq!(cache.saved, cache.keys);
    }

    /// Unreadable receipts hold the items of the saved read, after a restart too, and every
    /// item when nothing is saved.
    #[test]
    fn unreadable_receipts_follow_the_saved_keys_through_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SAVED);
        let mut first = Cache::EMPTY;
        first.refresh(Some(&path), || Ok(Some(installed_index())));
        let mut restarted = Cache::EMPTY;
        restarted.refresh(Some(&path), || Err("receipts: lost".into()));
        assert!(
            matches!(restarted.verdict("plangraph:A"), Verdict::Wait(text) if text.contains("lost"))
        );
        assert_eq!(restarted.verdict("plangraph:B"), Verdict::Unwatched);
        let mut bare = Cache::EMPTY;
        bare.refresh(Some(&dir.path().join("none")), || {
            Err("receipts: lost".into())
        });
        assert!(
            matches!(bare.verdict("plangraph:B"), Verdict::Wait(text) if text.contains("no earlier read"))
        );
    }
}
