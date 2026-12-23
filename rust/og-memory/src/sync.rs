//! Scheduled scan of Claude memory directories through the same verified import
//! path. Off by default: a run does nothing until `enabled` exists in the state
//! directory (`og-memory sync-enable`; `og-memory sync-disable` is the rollback).
//!
//! State files (all in the state directory, never next to the memory files):
//! `lock` (one runner), `checkpoint.json` (format number; input -> verified hash,
//! out while its import runs and back only after a verified or duplicate
//! outcome), `blocked.json` (retained-blocked inputs
//! with reason and attempts), `pending.json` (first time each unsaved input was
//! seen, for lag), `status.json` (last run) and `last-manifest.json`.
use crate::{
    claude_dir::{discover_memory_dirs, is_directory, memory_files, Files},
    import::{import_dir, Entry, Status},
    io::{Memory, Transport},
    manifest::{write_json_atomic, Manifest, ProjectReport},
    memory_file::content_hash,
    Capabilities,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

pub const ENABLED: &str = "enabled";
pub const PROJECT_MAP: &str = "project-map.json";
/// Content refusals are retried this many times per unchanged file, then only
/// reported; transport failures are retried on every run.
pub const MAX_ATTEMPTS: u32 = 3;
const SECRET_REFUSAL: &str = "RefusedSecret";
const SECRET_POLICY: u8 = 1;
const CHECKPOINT_FORMAT: u32 = 2;

/// `checkpoint.json`. The released file is the bare map without a number: its
/// entries count as not seen, so every file is read once more.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Checkpoint {
    format: u32,
    files: BTreeMap<String, String>,
}

pub struct Config {
    pub root: PathBuf,
    pub state: PathBuf,
    pub actor: String,
    pub home: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedInput {
    pub hash: String,
    pub reason: String,
    pub attempts: u32,
    #[serde(default)]
    pub secret_policy: u8,
    pub project: Option<String>,
}

impl BlockedInput {
    /// Retry refusals from a previous secret policy with a fresh attempt budget.
    fn current_policy(&self) -> bool {
        self.reason != SECRET_REFUSAL || self.secret_policy == SECRET_POLICY
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub checkpoint: BTreeMap<String, String>,
    pub blocked: BTreeMap<String, BlockedInput>,
    pub pending: BTreeMap<String, u64>,
}

#[derive(Debug)]
pub enum Outcome {
    Disabled,
    Busy,
    Ran {
        manifest: Manifest,
        lag_seconds: u64,
    },
}

fn read_json<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> io::Result<T> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

impl State {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let saved: Checkpoint = read_json(&dir.join("checkpoint.json"))?;
        Ok(Self {
            checkpoint: if saved.format == CHECKPOINT_FORMAT {
                saved.files
            } else {
                BTreeMap::new()
            },
            blocked: read_json(&dir.join("blocked.json"))?,
            pending: read_json(&dir.join("pending.json"))?,
        })
    }
    fn save(&self, dir: &Path) -> io::Result<()> {
        self.save_checkpoint(dir)?;
        write_json_atomic(&dir.join("blocked.json"), &self.blocked)?;
        write_json_atomic(&dir.join("pending.json"), &self.pending)
    }
    fn save_checkpoint(&self, dir: &Path) -> io::Result<()> {
        let saved = serde_json::json!({"format":CHECKPOINT_FORMAT,"files":self.checkpoint});
        write_json_atomic(&dir.join("checkpoint.json"), &saved)
    }
    /// Retained-blocked inputs of one project, for recall: (input, reason).
    pub fn retained(&self, project: &str) -> Vec<(String, String)> {
        self.blocked
            .iter()
            .filter(|(_, b)| b.project.as_deref() == Some(project))
            .map(|(k, b)| (k.clone(), b.reason.clone()))
            .collect()
    }
    /// Drop unresolved inputs proven absent and keep those from unreadable projects.
    fn prune_missing(&mut self, seen: &BTreeSet<String>, unreadable: &BTreeMap<String, io::Error>) {
        let keep = |key: &str| {
            seen.contains(key)
                || unreadable.keys().any(|dir| {
                    key.strip_prefix(dir)
                        .is_some_and(|suffix| suffix.starts_with(':'))
                })
        };
        self.blocked.retain(|key, _| keep(key));
        self.pending.retain(|key, _| keep(key));
    }
    fn record(
        &mut self,
        key: String,
        hash: String,
        entry: &Entry,
        project: Option<&str>,
        now: u64,
    ) {
        if matches!(entry.status, Status::Verified | Status::Duplicate) {
            self.checkpoint.insert(key.clone(), hash);
            self.blocked.remove(&key);
            self.pending.remove(&key);
            return;
        }
        let attempts = match self.blocked.get(&key) {
            // Waiting for another writer uses up no retry.
            _ if entry.reason.as_deref() == Some(crate::import::WAITING) => 0,
            Some(b) if b.hash == hash && b.current_policy() => b.attempts.saturating_add(1),
            _ => 1,
        };
        self.blocked.insert(
            key.clone(),
            BlockedInput {
                hash,
                reason: entry.reason.clone().unwrap_or_default(),
                attempts,
                secret_policy: SECRET_POLICY,
                project: project.map(str::to_owned),
            },
        );
        self.pending.entry(key).or_insert(now);
    }
    /// An unresolved project is retried every run (no network is involved), so a
    /// later `project-map.json` entry takes effect without a file change.
    fn exhausted(&self, key: &str, hash: &str) -> bool {
        self.blocked.get(key).is_some_and(|b| {
            b.hash == hash
                && b.current_policy()
                && b.attempts >= MAX_ATTEMPTS
                && b.reason != crate::import::UNRESOLVED
                && !Entry::blocked("", b.reason.clone()).transport_failure()
        })
    }
}

pub fn enabled(state: &Path) -> bool {
    state.join(ENABLED).is_file()
}
pub fn set_enabled(state: &Path, on: bool) -> io::Result<()> {
    fs::create_dir_all(state)?;
    let flag = state.join(ENABLED);
    if on {
        fs::write(flag, b"on\n")
    } else {
        match fs::remove_file(flag) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// One scan. Inputs whose hash matches the checkpoint are skipped; the rest go
/// through `import_dir` and update the state per outcome.
pub fn run<T: Transport>(
    m: &mut Memory<T>,
    caps: &Capabilities,
    cfg: &Config,
    now: impl Fn() -> u64,
) -> io::Result<Outcome> {
    run_with_reader(m, caps, cfg, now, memory_files)
}

/// Read the discovered memory directories under the scan lock.
fn run_with_reader<T: Transport>(
    m: &mut Memory<T>,
    caps: &Capabilities,
    cfg: &Config,
    now: impl Fn() -> u64,
    mut read: impl FnMut(&Path) -> io::Result<Files>,
) -> io::Result<Outcome> {
    if !enabled(&cfg.state) {
        return Ok(Outcome::Disabled);
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(cfg.state.join("lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Ok(Outcome::Busy),
        Err(fs::TryLockError::Error(e)) => return Err(e),
    }
    let started = now();
    let mut state = State::load(&cfg.state)?;
    let mut manifest = Manifest::new("sync", &cfg.actor, started);
    // Directories without transcripts cannot name their project; `project-map.json`
    // ({"<Claude project dir>": "<slug>"}) names it explicitly.
    let map: BTreeMap<String, String> = read_json(&cfg.state.join(PROJECT_MAP))?;
    let mut seen = BTreeSet::new();
    let inventory = discover_memory_dirs(&cfg.root, &cfg.home)?;
    let mut unreadable = inventory.unreadable;
    for mut dir in inventory.dirs {
        if let Some(slug) = map.get(&dir.dir_name) {
            dir.project = Some(slug.clone());
        }
        let (files, excluded) = match read(&dir.path) {
            Ok(files) => files,
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && matches!(is_directory(&dir.path), Ok(false)) =>
            {
                continue;
            }
            Err(error) => {
                unreadable.insert(dir.dir_name, error);
                continue;
            }
        };
        let prefix = format!("{}:", dir.dir_name);
        let mut keys = Vec::new();
        let mut changed = Vec::new();
        for (name, bytes) in files {
            let key = format!("{prefix}{name}");
            seen.insert(key.clone());
            let hash = content_hash(&bytes);
            if state.checkpoint.get(&key) == Some(&hash) || state.exhausted(&key, &hash) {
                continue;
            }
            keys.push((key, hash));
            changed.push((name, bytes));
        }
        if changed.is_empty() {
            continue;
        }
        // Gone from disk before the import: a run that ends inside it leaves no
        // entry that would pass over what it half wrote.
        let mut dropped = false;
        for (key, _) in &keys {
            dropped |= state.checkpoint.remove(key).is_some();
        }
        if dropped {
            state.save_checkpoint(&cfg.state)?;
        }
        let entries = import_dir(Some(&mut *m), caps, &dir, &cfg.actor, &changed, false);
        for ((key, hash), entry) in keys.into_iter().zip(&entries) {
            state.record(key, hash, entry, dir.project.as_deref(), started);
        }
        manifest.projects.push(ProjectReport {
            dir: dir.dir_name.clone(),
            project: dir.project.clone(),
            entries,
            excluded,
        });
    }
    state.prune_missing(&seen, &unreadable);
    let finished = now();
    manifest.finish(finished);
    state.save(&cfg.state)?;
    let lag_seconds = state
        .pending
        .values()
        .min()
        .map_or(0, |first| finished.saturating_sub(*first));
    let status = serde_json::json!({
        "last_run_unix": finished, "counts": manifest.counts,
        "pending": state.pending.len(), "oldest_pending_age_s": lag_seconds,
        "unreadable_directories": unreadable.len(),
    });
    write_json_atomic(&cfg.state.join("status.json"), &status)?;
    write_json_atomic(&cfg.state.join("last-manifest.json"), &manifest)?;
    if let Some(error) = unreadable.into_values().next() {
        return Err(error);
    }
    Ok(Outcome::Ran {
        manifest,
        lag_seconds,
    })
}

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;
