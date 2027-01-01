//! Find delivered item keys in a pinned default-ref interval.
#[cfg(unix)]
pub(super) mod cursor;

use super::{deploy_snapshot::objects::trailer_values, merge_refresh::valid_ref};
use gix::ObjectId;
use pg_worker_core::host_command::capture;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
    time::{Duration, Instant},
};

const MAX_COMMITS: usize = 10_000;
type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize)]
pub(super) struct Request {
    pub(super) repo: PathBuf,
    pub(super) reference: String,
    pub(super) cursor: String,
    pub(super) active_keys: BTreeSet<String>,
    #[serde(default)]
    pub(super) unresolved: BTreeSet<String>,
}

#[derive(Clone, Serialize)]
pub(super) struct Scope {
    pub(super) cursor: String,
    pub(super) tip: String,
    pub(super) keys: BTreeSet<String>,
}

impl Request {
    /// Restrict immutable deliveries and durable retries to currently active Keeper rows.
    pub(super) fn plan(&self, deadline: Instant) -> Result<Scope> {
        let mut scope = self.deliveries(deadline)?;
        // The frozen close policy checks both full and bare names across repositories.
        let named = std::mem::take(&mut scope.keys);
        scope.keys.extend(
            self.active_keys
                .iter()
                .filter(|key| {
                    if !valid_key(key) {
                        return false;
                    }
                    let bare = key.split_once(':').map_or(key.as_str(), |(_, bare)| bare);
                    self.unresolved.contains(*key) || named.contains(*key) || named.contains(bare)
                })
                .cloned(),
        );
        if pin(&self.repo, &self.reference, deadline)? != scope.tip {
            return Err("merge scope tip changed during selection".into());
        }
        Ok(scope)
    }

    fn deliveries(&self, deadline: Instant) -> Result<Scope> {
        let tip = pin(&self.repo, &self.reference, deadline)?;
        let cursor = &self.cursor;
        let base = ObjectId::from_hex(cursor.as_bytes())
            .map_err(|_| "invalid merge scope cursor, expected a full object id")?;
        let repo = gix::open_opts(&self.repo, gix::open::Options::isolated())
            .map_err(|_| "cannot open merge scope repository")?;
        let refs = repo
            .references()
            .map_err(|_| "cannot read merge scope refs")?;
        if repo
            .is_shallow()
            .map_err(|_| "cannot read shallow boundary")?
            || refs
                .prefixed("refs/replace/")
                .map_err(|_| "cannot check merge scope replacement refs")?
                .next()
                .is_some()
        {
            return Err("merge scope requires complete history without replacement refs".into());
        }
        check_cursor(&repo, base, &tip, deadline)?;
        let hidden = format!("^{base}");
        let max = format!("--max-count={}", MAX_COMMITS + 1);
        let output = git(
            &self.repo,
            &[
                "rev-list",
                "--topo-order",
                &max,
                "--end-of-options",
                &tip,
                &hidden,
            ],
            deadline,
        )?;
        let deliveries = commit_records(&repo, &output, deadline)?;
        let mut cancelled = HashSet::new();
        let mut keys = BTreeSet::new();
        // Topological order guarantees that cancellation precedes the delivery it targets.
        for record in &deliveries {
            if cancelled.contains(&record.id) {
                continue;
            }
            if let Some(revert) = &record.revert {
                self.cancel(revert, &record.id, &deliveries, &mut cancelled, deadline)?;
                continue;
            }
            keys.extend(record.names.iter().cloned());
        }
        Ok(Scope {
            cursor: base.to_string(),
            tip,
            keys,
        })
    }

    fn cancel(
        &self,
        revert: &Revert,
        source: &str,
        deliveries: &[Commit],
        cancelled: &mut HashSet<String>,
        deadline: Instant,
    ) -> Result<()> {
        if let Some(target) = &revert.target {
            let spec = format!("{target}^{{commit}}");
            if let Some(target) = git_optional(
                &self.repo,
                &["rev-parse", "--verify", "--end-of-options", &spec],
                deadline,
            )? {
                let target = target.trim();
                let parents = git(
                    &self.repo,
                    &["rev-list", "--parents", "-n1", "--end-of-options", target],
                    deadline,
                )?;
                if let Some(parent) = parents.split_whitespace().nth(1) {
                    let hidden = format!("^{parent}");
                    let introduced = git(
                        &self.repo,
                        &["rev-list", "--end-of-options", target, &hidden],
                        deadline,
                    )?;
                    cancelled.extend(introduced.split_whitespace().map(str::to_owned));
                } else {
                    cancelled.insert(target.to_owned());
                }
                return Ok(());
            }
        }
        if !revert.names.is_empty() {
            for candidate in deliveries {
                if candidate.id != source
                    && candidate
                        .names
                        .iter()
                        .any(|name| revert.names.contains(name))
                    && git_optional(
                        &self.repo,
                        &[
                            "merge-base",
                            "--is-ancestor",
                            "--end-of-options",
                            &candidate.id,
                            source,
                        ],
                        deadline,
                    )?
                    .is_some()
                {
                    cancelled.insert(candidate.id.clone());
                }
            }
        }
        Ok(())
    }
}

/// Distinguish a force-push or side-branch cursor from a continuation of the same default.
fn check_cursor(
    repo: &gix::Repository,
    base: ObjectId,
    tip: &str,
    deadline: Instant,
) -> Result<()> {
    find_cursor(repo, tip, deadline, |commit| commit == base)?
        .map(|_| ())
        .ok_or_else(|| "merge scope cursor is outside the retained first-parent history".into())
}

/// Take the newest recorded merge actually on this repository's default history.
pub(super) fn bootstrap_cursor(
    repo: &Path,
    tip: &str,
    recorded: &BTreeSet<ObjectId>,
    deadline: Instant,
) -> Result<String> {
    if recorded.is_empty() {
        return Ok(tip.to_owned());
    }
    let repo = gix::open_opts(repo, gix::open::Options::isolated())
        .map_err(|_| "cannot open merge scope repository")?;
    Ok(
        find_cursor(&repo, tip, deadline, |commit| recorded.contains(&commit))?
            .map_or_else(|| tip.to_owned(), |seed| seed.to_string()),
    )
}

/// Walk the bounded first-parent history shared by normal and automatic cursor selection.
fn find_cursor(
    repo: &gix::Repository,
    tip: &str,
    deadline: Instant,
    matches: impl Fn(ObjectId) -> bool,
) -> Result<Option<ObjectId>> {
    let mut current = ObjectId::from_hex(tip.as_bytes()).map_err(|_| "invalid pinned tip")?;
    for _ in 0..=MAX_COMMITS {
        if Instant::now() >= deadline {
            return Err("merge scope deadline elapsed".into());
        }
        let commit = repo
            .find_commit(current)
            .map_err(|_| "merge scope history is incomplete")?;
        if matches(current) {
            return Ok(Some(current));
        }
        let Some(parent) = commit.parent_ids().next() else {
            break;
        };
        current = parent.detach();
    }
    Ok(None)
}

pub(super) fn pin(repo: &Path, reference: &str, deadline: Instant) -> Result<String> {
    if !valid_ref(reference) {
        return Err("invalid merge scope default ref".into());
    }
    let spec = format!("{reference}^{{commit}}");
    let oid = git(
        repo,
        &["rev-parse", "--verify", "--end-of-options", &spec],
        deadline,
    )?;
    ObjectId::from_hex(oid.trim().as_bytes())
        .map(|id| id.to_string())
        .map_err(|_| "invalid pinned tip".into())
}

struct Commit {
    id: String,
    names: Vec<String>,
    revert: Option<Revert>,
}

/// Read commit messages individually so subprocess output stays bounded by the ID count.
fn commit_records(repo: &gix::Repository, output: &str, deadline: Instant) -> Result<Vec<Commit>> {
    if output.lines().count() > MAX_COMMITS {
        return Err("invalid or oversized merge scope history".into());
    }
    output
        .lines()
        .map(|sha| {
            if Instant::now() >= deadline {
                return Err("merge scope deadline elapsed".into());
            }
            let id = ObjectId::from_hex(sha.as_bytes()).map_err(|_| "invalid scope commit id")?;
            let commit = repo
                .find_commit(id)
                .map_err(|_| "merge scope history is incomplete")?;
            let message = std::str::from_utf8(commit.message_raw_sloppy().as_ref())
                .map_err(|_| "invalid scope commit message")?;
            let mut names = trailer_values(message, "Plan-Item");
            let revert = Revert::from_message(message, &names);
            if revert.is_none() && commit.parent_ids().nth(1).is_some() {
                names.extend(body_items(message).map(str::to_owned));
            }
            names.retain(|key| valid_key(key));
            Ok(Commit {
                id: sha.to_owned(),
                names,
                revert,
            })
        })
        .collect()
}

/// Match the frozen index's historical Plan-Item body lines on merge commits.
fn body_items(message: &str) -> impl Iterator<Item = &str> {
    message.lines().skip(1).filter_map(|line| {
        let (label, value) = line.split_once(':')?;
        label
            .eq_ignore_ascii_case("Plan-Item")
            .then(|| value.trim_matches([' ', '\t']))
    })
}

static TARGET: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)\bThis reverts commit ([0-9a-f]{7,40})\b").unwrap());
static DROP: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)^Train [0-9]+: drop([ \t]|$)").unwrap());

/// Whether a commit message undoes work: a revert or a historical train drop.
pub(super) fn cancels(message: &str) -> bool {
    let subject = message.lines().next().unwrap_or_default();
    TARGET.is_match(message)
        || DROP.is_match(subject)
        || !trailer_values(message, "Dropped-Part").is_empty()
        || subject.to_ascii_lowercase().starts_with("revert")
}

struct Revert {
    target: Option<String>,
    names: BTreeSet<String>,
}

impl Revert {
    fn from_message(message: &str, work: &[String]) -> Option<Self> {
        static LEGACY: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?i)\brevers(?:e|t)\w* (?:[^\n]*?merge )?([0-9a-f]{7,40})\b")
                .unwrap()
        });
        if !cancels(message) {
            return None;
        }
        let subject = message.lines().next().unwrap_or_default();
        let dropped = trailer_values(message, "Dropped-Part");
        let target = TARGET.captures(message);
        let drop = DROP.is_match(subject);
        let names: BTreeSet<_> = dropped.into_iter().chain(work.iter().cloned()).collect();
        let target = target.or_else(|| {
            (drop && names.is_empty())
                .then(|| LEGACY.captures(message))
                .flatten()
        });
        Some(Self {
            target: target.map(|found| found[1].to_ascii_lowercase()),
            names,
        })
    }
}

fn valid_key(name: &str) -> bool {
    let valid = |value: &str| {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    };
    if let Some((namespace, bare)) = name.split_once(':') {
        return valid(namespace) && valid(bare);
    }
    valid(name)
}

fn git(repo: &Path, args: &[&str], deadline: Instant) -> Result<String> {
    git_optional(repo, args, deadline)?
        .ok_or_else(|| format!("git {} refused merge scope", args[0]))
}

fn git_optional(repo: &Path, args: &[&str], deadline: Instant) -> Result<Option<String>> {
    let timeout = deadline.saturating_duration_since(Instant::now());
    if timeout.is_zero() {
        return Err("merge scope deadline elapsed".into());
    }
    let output = capture(
        Command::new("git").current_dir(repo).args(args),
        timeout.min(Duration::from_secs(20)),
    )
    .map_err(|error| format!("git {} for merge scope: {error}", args[0]))?;
    if !output.status.success() {
        if matches!(
            (args[0], output.status.code()),
            ("rev-parse", Some(128)) | ("merge-base", Some(1))
        ) {
            return Ok(None);
        }
        return Err(format!("git {} failed reading merge scope", args[0]));
    }
    String::from_utf8(output.stdout)
        .map(Some)
        .map_err(|_| "invalid merge scope history text".into())
}
