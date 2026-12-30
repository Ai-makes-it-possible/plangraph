//! Incremental Codex and Claude telemetry, local to the inventory collector.
use checkpoint::{Checkpoint, LocalPath, MAX_CURSORS, MAX_MESSAGES};
use events::{Snapshot, Usage};
use pg_worker_core::{
    resource_history::harness::{session_tag, Coverage, Page, Session, RETAIN},
    run::{record_file::open_record, record_io::ensure_private_dir},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant, UNIX_EPOCH},
};
use walk::Walk;

#[path = "agent_view_harness_checkout.rs"]
pub(super) mod checkout;
#[path = "agent_view_harness_checkpoint.rs"]
pub(super) mod checkpoint;
#[path = "agent_view_harness_events.rs"]
mod events;
#[cfg(test)]
#[path = "agent_view_harness_tests.rs"]
mod tests;
#[path = "agent_view_harness_walk.rs"]
mod walk;

#[derive(Clone, Copy)]
enum Harness {
    Codex,
    Claude,
}

const MAX_LINE: u64 = 4 * 1024 * 1024;
const SAMPLE: u64 = 2048;

#[derive(Default, Deserialize, Serialize)]
struct Cursor {
    offset: u64,
    modified: i64,
    identity: Option<(u64, u64)>,
    guard: Option<[u8; 32]>,
    cwd: Option<LocalPath>,
    summary: Session,
    claude_usage: BTreeMap<String, Usage>,
    identified: bool,
    skipping: bool,
    recorded_branch: Option<String>,
    turn_end: Option<i64>,
    usage_limited: bool,
    #[serde(skip)]
    message_limit: Option<usize>,
}

impl Cursor {
    /// Keep checkout facts once read and retry unavailable metadata without growing the transcript.
    fn identify(&mut self, repositories: &mut BTreeMap<PathBuf, Option<String>>, until: Instant) {
        if let Some(cwd) = self.cwd.as_ref().map(LocalPath::path) {
            if !self.identified && Instant::now() < until {
                self.identified =
                    checkout::identify(cwd, &mut self.summary, self.recorded_branch.as_deref());
            }
            if self.summary.repository.is_none() && Instant::now() < until {
                let matches_branch = self.recorded_branch.as_deref().is_none_or(|recorded| {
                    checkout::branch(cwd)
                        .is_some_and(|(_, branch)| session_tag(&branch) == recorded)
                });
                if matches_branch {
                    self.summary.repository = checkout::resolve(cwd, repositories);
                }
            }
        }
    }

    /// Detect replacement of the file or of the consumed prefix before using a saved offset.
    fn verify(&mut self, file: &mut File) -> io::Result<()> {
        let meta = file.metadata()?;
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            Some((meta.dev(), meta.ino()))
        };
        #[cfg(not(unix))]
        let identity = None;
        if self.usage_limited
            && self
                .message_limit
                .is_some_and(|limit| limit > self.claude_usage.len())
            || meta.len() < self.offset
            || self.identity != identity
            || self.offset != 0 && Some(fingerprint(file, self.offset)?) != self.guard
        {
            let message_limit = self.message_limit;
            *self = Self {
                message_limit,
                ..Self::default()
            };
        }
        self.identity = identity;
        self.modified = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_or(0, |at| at.as_secs() as i64);
        Ok(())
    }

    /// Resume from the saved offset, leaving an incomplete trailing line for a later poll.
    fn scan(
        &mut self,
        path: &Path,
        harness: Harness,
        deadline: Instant,
        repositories: &mut BTreeMap<PathBuf, Option<String>>,
    ) -> io::Result<()> {
        let mut file = open_record(path)?;
        self.verify(&mut file)?;
        self.identify(repositories, deadline);
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        self.summary.scan_pending = true;
        while Instant::now() < deadline {
            if self.skipping {
                let pending = reader.fill_buf()?;
                if pending.is_empty() {
                    self.summary.scan_pending = false;
                    break;
                }
                let end = pending.iter().position(|byte| *byte == b'\n');
                let count = end.map_or(pending.len(), |at| at + 1);
                reader.consume(count);
                self.offset += count as u64;
                self.skipping = end.is_none();
                continue;
            }
            line.clear();
            let count = reader
                .by_ref()
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut line)?;
            let ended = line.last() == Some(&b'\n');
            if count as u64 > MAX_LINE {
                self.summary.skipped_lines = self.summary.skipped_lines.saturating_add(1);
                self.skipping = !ended;
                self.offset += count as u64;
            } else if ended {
                self.offset += count as u64;
                match serde_json::from_slice::<Value>(&line) {
                    Ok(row) if row.is_object() => self.event(&row, harness),
                    _ => self.summary.skipped_lines = self.summary.skipped_lines.saturating_add(1),
                }
            } else {
                self.summary.scan_pending = false;
                break;
            }
        }
        self.identify(repositories, deadline);
        self.guard = (self.offset != 0)
            .then(|| fingerprint(reader.get_mut(), self.offset))
            .transpose()?;
        Ok(())
    }
}

/// Sample both the prefix and resume boundary, regardless of whether the file grew.
fn fingerprint(file: &mut File, offset: u64) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut bytes = [0; SAMPLE as usize];
    let len = offset.min(SAMPLE) as usize;
    for start in [0, offset.saturating_sub(SAMPLE)] {
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut bytes[..len])?;
        hash.update(&bytes[..len]);
        if offset <= SAMPLE {
            break;
        }
    }
    Ok(hash.finalize().into())
}

/// Advance both harness sweeps within the work budget and keep delivery independent of discovery.
fn collect(
    home: &Path,
    roots: [PathBuf; 2],
    now: i64,
    budget: Duration,
    roles: impl FnOnce() -> Option<checkout::Roles>,
) -> io::Result<Page> {
    let cache = home.join(".local/state/plangraph");
    ensure_private_dir(&cache)?;
    let path = cache.join("agents-harness-cursors.json");
    let _lock = pg_worker_core::lockfile::lock_private(
        &path.with_extension("lock"),
        Duration::from_millis(30),
    )
    .map_err(io::Error::other)?;
    let checkpoint::Loaded {
        mut state,
        encoded,
        rebuilt,
    } = Checkpoint::load(&path)?;
    let offer_path = cache.join("agents-harness-offers.json");
    let (mut offers, offers_rebuilt) = checkpoint::load_offers(&offer_path)?;
    // An offer is never an acknowledgement. Keep aged rows within a separate replay window.
    state
        .transcripts
        .retain(|_, cursor| cursor.modified >= now - 2 * RETAIN);
    let mut snapshot = scan(&roots, &mut state, now, budget);
    let saved = state.save(&path, &encoded);
    let roles = roles();
    if rebuilt || offers_rebuilt {
        snapshot.errors += 1;
        snapshot.reason = Some("checkpoint_rebuilt");
    } else if roles.as_ref().is_none_or(checkout::Roles::incomplete) {
        snapshot.reason = Some("roles_unavailable");
    }
    let mut page = snapshot.page(roles.as_ref(), now, &mut offers);
    if checkpoint::save_offers(&offer_path, &offers).is_err() || saved.is_err() {
        page.coverage.complete = false;
        page.coverage.reason = Some("checkpoint_unavailable".into());
    }
    Ok(page)
}

/// Scan a bounded number of entries, preserving persistent sweep failures until the next sweep.
fn scan(roots: &[PathBuf; 2], state: &mut Checkpoint, now: i64, budget: Duration) -> Snapshot {
    const MAX_STEPS: usize = 2048;
    let mut result = Snapshot::default();
    let mut repositories = BTreeMap::new();
    let mut messages = state.message_count();
    for ((walk, root), (depth, harness)) in state
        .frontier
        .iter_mut()
        .zip(roots)
        .zip([(3, Harness::Codex), (1, Harness::Claude)])
    {
        let end = Instant::now() + budget / 2;
        let Ok(cutoff) = walk.begin(root, depth, now - RETAIN) else {
            result.errors += 1;
            continue;
        };
        for _ in 0..MAX_STEPS {
            if !walk.pending() || Instant::now() >= end {
                break;
            }
            let file = match walk.step(matches!(harness, Harness::Codex)) {
                Ok(Some(file)) => file,
                Ok(None) => continue,
                Err(_) => {
                    result.errors += 1;
                    continue;
                }
            };
            match recent(file.path(), cutoff) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => {
                    walk.fail();
                    result.errors += 1;
                    continue;
                }
            }
            if state.transcripts.len() >= MAX_CURSORS && !state.transcripts.contains_key(&file) {
                walk.fail();
                result.reason = Some("checkpoint_limit");
                continue;
            }
            let cursor = state.transcripts.entry(file.clone()).or_default();
            messages -= cursor.claude_usage.len();
            cursor.message_limit = Some(MAX_MESSAGES - messages);
            if cursor
                .scan(file.path(), harness, end, &mut repositories)
                .is_err()
            {
                walk.fail();
                result.errors += 1;
                cursor.summary.scan_pending = true;
            } else if cursor.summary.scan_pending {
                walk.retry(file);
            }
            messages += cursor.claude_usage.len();
        }
        result.incomplete |= walk.finish();
    }
    result.rows = events::summaries(&state.transcripts);
    result.skipped = state
        .transcripts
        .values()
        .map(|cursor| cursor.summary.skipped_lines)
        .fold(0, u64::saturating_add);
    if state
        .transcripts
        .values()
        .any(|cursor| cursor.usage_limited)
    {
        result.reason = Some("checkpoint_limit");
    }
    result
}

/// Ignore transcripts outside the retention window before reopening them.
fn recent(path: &Path, cutoff: i64) -> io::Result<bool> {
    let stamp = match fs::symlink_metadata(path) {
        Ok(meta) => meta.modified()?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    Ok(stamp
        .duration_since(UNIX_EPOCH)
        .is_ok_and(|stamp| stamp.as_secs() as i64 >= cutoff))
}

/// Scan while inventory runs and give the completed role handoff its own reply budget.
pub(super) fn start(home: &Path, now: i64) -> impl FnOnce(checkout::Roles) -> Page {
    let codex = std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
    let claude =
        std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), PathBuf::from);
    start_with_roots(
        home,
        [codex.join("sessions"), claude.join("projects")],
        now,
        super::agent_view_measure::budget(),
    )
}

/// Start transcript discovery and return the role join that obtains the bounded reply.
fn start_with_roots(
    home: &Path,
    roots: [PathBuf; 2],
    now: i64,
    limit: Duration,
) -> impl FnOnce(checkout::Roles) -> Page {
    let (sender, receiver) = mpsc::channel();
    let (roles, assigned) = mpsc::channel();
    let home = home.to_owned();
    std::thread::spawn(move || {
        let result = collect(&home, roots, now, limit / 3, || assigned.recv().ok());
        let _ = sender.send(result);
    });
    move |assigned| {
        let _ = roles.send(assigned);
        let reason = match receiver.recv_timeout(limit) {
            Ok(Ok(page)) => return page,
            Ok(Err(error)) => super::agent_view::why(&error),
            Err(_) => "timeout",
        };
        Page {
            coverage: Coverage {
                reason: Some(reason.into()),
                ..Coverage::default()
            },
            ..Page::default()
        }
    }
}
