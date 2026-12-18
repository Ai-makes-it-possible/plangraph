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

#[derive(Serialize)]
pub(super) struct Scope {
    cursor: String,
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
                "log",
                "-z",
                "--topo-order",
                "--no-show-signature",
                &max,
                "--format=%H%x00%P%x00%B",
                "--end-of-options",
                &tip,
                &hidden,
            ],
            deadline,
        )?;
        let deliveries = commit_records(&output)?;
        let mut cancelled = HashSet::new();
        let mut keys = BTreeSet::new();
        // Topological order guarantees that cancellation precedes the delivery it targets.
        for record in &deliveries {
            if cancelled.contains(record.id) {
                continue;
            }
            let names = trailer_values(record.message, "Plan-Item");
            if let Some(revert) = Revert::from_message(record.message, &names) {
                self.cancel(&revert, record.id, &deliveries, &mut cancelled, deadline)?;
                continue;
            }
            keys.extend(names.into_iter().filter(|name| valid_key(name)));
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
        deliveries: &[Commit<'_>],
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
                    && trailer_values(candidate.message, "Plan-Item")
                        .iter()
                        .any(|name| revert.names.contains(name))
                    && git_optional(
                        &self.repo,
                        &[
                            "merge-base",
                            "--is-ancestor",
                            "--end-of-options",
                            candidate.id,
                            source,
                        ],
                        deadline,
                    )?
                    .is_some()
                {
                    cancelled.insert(candidate.id.to_owned());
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
    let mut current = ObjectId::from_hex(tip.as_bytes()).map_err(|_| "invalid pinned tip")?;
    for _ in 0..=MAX_COMMITS {
        if Instant::now() >= deadline {
            return Err("merge scope deadline elapsed".into());
        }
        let commit = repo
            .find_commit(current)
            .map_err(|_| "merge scope history is incomplete")?;
        if current == base {
            return Ok(());
        }
        let Some(parent) = commit.parent_ids().next() else {
            break;
        };
        current = parent.detach();
    }
    Err("merge scope cursor is outside the retained first-parent history".into())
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

struct Commit<'a> {
    id: &'a str,
    message: &'a str,
}

fn commit_records(output: &str) -> Result<Vec<Commit<'_>>> {
    let parts: Vec<_> = output.split_terminator('\0').collect();
    let (rows, remainder) = parts.as_chunks::<3>();
    if !remainder.is_empty() || rows.len() > MAX_COMMITS {
        return Err("invalid or oversized merge scope history".into());
    }
    rows.iter()
        .map(|row| {
            ObjectId::from_hex(row[0].as_bytes()).map_err(|_| "invalid scope commit id")?;
            Ok(Commit {
                id: row[0],
                message: row[2],
            })
        })
        .collect()
}

struct Revert {
    target: Option<String>,
    names: BTreeSet<String>,
}

impl Revert {
    fn from_message(message: &str, work: &[String]) -> Option<Self> {
        static TARGET: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?i)\bThis reverts commit ([0-9a-f]{7,40})\b").unwrap()
        });
        static LEGACY: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?i)\brevers(?:e|t)\w* (?:[^\n]*?merge )?([0-9a-f]{7,40})\b")
                .unwrap()
        });
        static DROP: LazyLock<regex::Regex> =
            LazyLock::new(|| regex::Regex::new(r"(?i)^Train [0-9]+: drop([ \t]|$)").unwrap());
        let subject = message.lines().next().unwrap_or_default();
        let dropped = trailer_values(message, "Dropped-Part");
        let target = TARGET.captures(message);
        let drop = DROP.is_match(subject);
        if target.is_none()
            && !drop
            && dropped.is_empty()
            && !subject.to_ascii_lowercase().starts_with("revert")
        {
            return None;
        }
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
