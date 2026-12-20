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
        let deliveries = commit_records(&repo, &output, deadline, true)?;
        let mut cancelled = HashSet::new();
        let mut keys = BTreeSet::new();
        // Topological order guarantees that cancellation precedes the delivery it targets.
        for record in &deliveries {
            if cancelled.contains(&record.id) {
                continue;
            }
            if let Some(revert) = &record.revert {
                Self::cancel(
                    &self.repo,
                    revert,
                    &record.id,
                    &deliveries,
                    &mut cancelled,
                    deadline,
                    |name| revert.names.contains(name),
                )?;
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
        repo: &Path,
        revert: &Revert,
        source: &str,
        deliveries: &[Commit],
        cancelled: &mut HashSet<String>,
        deadline: Instant,
        matches_name: impl Fn(&str) -> bool,
    ) -> Result<()> {
        if let Some(target) = &revert.target {
            let spec = format!("{target}^{{commit}}");
            if let Some(target) = git_optional(
                repo,
                &["rev-parse", "--verify", "--end-of-options", &spec],
                deadline,
            )? {
                let target = target.trim();
                let parents = git(
                    repo,
                    &["rev-list", "--parents", "-n1", "--end-of-options", target],
                    deadline,
                )?;
                if let Some(parent) = parents.split_whitespace().nth(1) {
                    let hidden = format!("^{parent}");
                    let introduced = git(
                        repo,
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
                    && candidate.revert.is_none()
                    && candidate.names.iter().any(|name| matches_name(name))
                    && git_optional(
                        repo,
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

/// Read live, exact Plan-Item deliveries for a single key without using merge-body mentions.
pub(crate) fn part_deliveries(
    path: &Path,
    reference: &str,
    key: &str,
    deadline: Instant,
) -> Result<(String, Vec<String>)> {
    if !valid_key(key) {
        return Err("invalid GO part key".into());
    }
    let bare = key.split_once(':').map_or(key, |(_, bare)| bare);
    let quoted = |name: &str| name.replace('.', "\\.");
    let grep = format!("^Plan-Item:[ \t]*({}|{})[ \t]*$", quoted(key), quoted(bare));
    let tip = pin(path, reference, deadline)?;
    let out = git(
        path,
        &[
            "log",
            "--format=%H",
            "--topo-order",
            "--no-show-signature",
            "-E",
            "--regexp-ignore-case",
            "--grep",
            &grep,
            "--grep",
            "^(Revert|Train [0-9]+: drop([ \t]|$)|This reverts commit |Dropped-Part:)",
            "--end-of-options",
            &tip,
        ],
        deadline,
    )?;
    let repo = gix::open_opts(path, gix::open::Options::isolated())
        .map_err(|_| "cannot open GO part repository")?;
    if repo
        .is_shallow()
        .map_err(|_| "cannot read shallow boundary")?
        || repo
            .references()
            .map_err(|_| "cannot read GO part refs")?
            .prefixed("refs/replace/")
            .map_err(|_| "cannot read replacement refs")?
            .next()
            .is_some()
    {
        return Err("GO part proof needs complete, unmodified history".into());
    }
    let deliveries = commit_records(&repo, &out, deadline, false)?;
    let mut cancelled = HashSet::new();
    for record in &deliveries {
        if let Some(revert) = record
            .revert
            .as_ref()
            .filter(|_| !cancelled.contains(&record.id))
        {
            Request::cancel(
                path,
                revert,
                &record.id,
                &deliveries,
                &mut cancelled,
                deadline,
                |name| (name == key || name == bare) && revert.names.contains(name),
            )?;
        }
    }
    let deliveries = deliveries
        .into_iter()
        .filter(|record| {
            record.revert.is_none()
                && !cancelled.contains(&record.id)
                && record.names.iter().any(|name| name == key || name == bare)
        })
        .map(|record| record.id)
        .collect();
    Ok((tip, deliveries))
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

struct Commit {
    id: String,
    names: Vec<String>,
    revert: Option<Revert>,
}

/// Read commit messages individually so subprocess output stays bounded by the ID count.
fn commit_records(
    repo: &gix::Repository,
    output: &str,
    deadline: Instant,
    include_body: bool,
) -> Result<Vec<Commit>> {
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
            if include_body && revert.is_none() && commit.parent_ids().nth(1).is_some() {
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
