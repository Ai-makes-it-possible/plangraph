//! Classification of one branch head against fresh main, by whitespace-exact git proofs only,
//! and the replacement records that prove a lane superseded.
use super::lane_cleanup::{append, flag, gh_host, pair, state_dir, USAGE};
use super::lane_remote::refresh;
use pg_worker_core::lane_delete::{self, run_git};
use pg_worker_core::lane_repo;
use serde::Deserialize;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq, Eq, Clone)]
pub(super) enum Class {
    Merged,
    /// Merging the head into main changes nothing (identical tree), so the whole branch delta is in main.
    InMain,
    Superseded(String),
    Stale,
    Live,
    /// A merged pull request still ends at this head.
    PrMerged,
    /// A branch outside `lane/*` that nothing shows as finished.
    Unmerged,
    Protected,
    Evidence,
    Unproven,
}

impl Class {
    pub fn label(&self) -> String {
        match self {
            Class::Merged => "merged".into(),
            Class::InMain => "in-main".into(),
            Class::Superseded(by) => format!("superseded-by:{by}"),
            Class::Stale => "stale".into(),
            Class::Live => "live".into(),
            Class::PrMerged => "pr-merged".into(),
            Class::Unmerged => "unmerged".into(),
            Class::Protected => "protected".into(),
            Class::Evidence => "evidence".into(),
            Class::Unproven => "unproven".into(),
        }
    }
    /// The label without its subject, for the per-class count.
    pub fn kind(&self) -> String {
        match self {
            Class::Superseded(_) => "superseded".into(),
            _ => self.label(),
        }
    }
}

#[derive(Deserialize, Clone)]
pub(super) struct Replacement {
    pub batch_key: String,
    pub old_ref: String,
    pub old_sha: String,
    pub new_ref: String,
    pub new_sha: String,
}

/// A proof read in a fixed form: no replace object stands in for a commit, and no log setting of
/// the checkout adds text to the answer.
fn git(repo: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    let mut fixed = vec!["--no-replace-objects", "-c", "log.showSignature=false"];
    fixed.extend_from_slice(args);
    run_git(repo, &fixed, 300).map_err(|e| e.to_string())
}

pub(super) fn ok(repo: &Path, args: &[&str]) -> Result<bool, String> {
    Ok(git(repo, args)?.status.success())
}

pub(super) fn out(repo: &Path, args: &[&str]) -> Result<String, String> {
    let o = git(repo, args)?;
    if !o.status.success() {
        return Err(format!("git {} failed", args.first().unwrap_or(&"")));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The commit of `sha` must be held here before anything is proven about it.
pub(super) fn present(repo: &Path, sha: &str) -> Result<(), String> {
    if ok(repo, &["cat-file", "-e", &format!("{sha}^{{commit}}")])? {
        Ok(())
    } else {
        Err("commit not fetched".into())
    }
}

pub(super) fn inside(repo: &Path, sha: &str, main: &str) -> Result<bool, String> {
    ok(repo, &["merge-base", "--is-ancestor", sha, main])
}

/// The committer time in the header of a raw commit object.
fn committed_at(commit: &str) -> Option<u64> {
    let header = commit.lines().take_while(|line| !line.is_empty());
    let line = header
        .into_iter()
        .find_map(|line| line.strip_prefix("committer "))?;
    line.split_whitespace().rev().nth(1)?.parse().ok()
}

/// Seconds since the commit date of `sha`; a date that does not parse is an error, never "old".
pub(super) fn age_secs(repo: &Path, sha: &str) -> Result<u64, String> {
    let commit = out(repo, &["cat-file", "commit", sha])?;
    let at = committed_at(&commit).ok_or("commit date unreadable")?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    Ok(now.saturating_sub(at))
}

/// Merging `other` into `base` is clean and yields base's own tree: every change of `other`
/// (merge commits and whitespace included) is already in `base`. Patch ids are never used:
/// they ignore whitespace, which can change behaviour.
pub(super) fn adds_nothing(repo: &Path, base: &str, other: &str) -> Result<bool, String> {
    let merged = git(repo, &["merge-tree", "--write-tree", base, other])?;
    if !merged.status.success() {
        return Ok(false);
    }
    let tree = String::from_utf8_lossy(&merged.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .to_string();
    Ok(lane_delete::valid_sha(&tree)
        && tree == out(repo, &["rev-parse", &format!("{base}^{{tree}}")])?.trim())
}

/// The old branch's whole delta is in the new branch or in main.
pub(super) fn preserved_by(repo: &Path, main: &str, old: &str, new: &str) -> Result<bool, String> {
    Ok(ok(repo, &["merge-base", "--is-ancestor", old, new])?
        || adds_nothing(repo, new, old)?
        || adds_nothing(repo, main, old)?)
}

pub(super) fn stem(reference: &str) -> (&str, u32) {
    match reference.rsplit_once("-r") {
        Some((stem, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
            (stem, n.parse().unwrap_or(0))
        }
        _ => (reference, 0),
    }
}

/// `heads` are the remote heads read in this run; a record counts only while both exact refs and
/// SHAs still stand there.
pub(super) fn classify(
    repo: &Path,
    main: &str,
    stale_days: u64,
    heads: &[(String, String)],
    reference: &str,
    sha: &str,
    records: &[Replacement],
) -> Result<Class, String> {
    present(repo, sha)?;
    if inside(repo, sha, main)? {
        return Ok(Class::Merged);
    }
    if adds_nothing(repo, main, sha)? {
        return Ok(Class::InMain);
    }
    for rec in records
        .iter()
        .filter(|r| r.old_ref == reference && r.old_sha == sha)
    {
        let (old_stem, old_n) = stem(&rec.old_ref);
        let (new_stem, new_n) = stem(&rec.new_ref);
        let live = heads
            .iter()
            .any(|(r, s)| *r == rec.new_ref && *s == rec.new_sha);
        if live
            && old_stem == new_stem
            && new_n > old_n
            && !rec.batch_key.is_empty()
            && preserved_by(repo, main, sha, &rec.new_sha)?
        {
            return Ok(Class::Superseded(rec.new_ref.clone()));
        }
    }
    Ok(if age_secs(repo, sha)? > stale_days * 86400 {
        Class::Stale
    } else {
        Class::Live
    })
}

pub(super) fn record_replacement(args: &[String]) -> Result<(), String> {
    let state = state_dir(args)?;
    let repo = PathBuf::from(flag(args, "--repo").ok_or(USAGE)?);
    let remote = flag(args, "--remote").unwrap_or_else(lane_delete::remote_name);
    let key = flag(args, "--batch-key")
        .filter(|k| !k.is_empty())
        .ok_or(USAGE)?;
    let (old_ref, old_sha) = pair(&flag(args, "--old").ok_or(USAGE)?)?;
    let (new_ref, new_sha) = pair(&flag(args, "--new").ok_or(USAGE)?)?;
    let (old_stem, old_n) = stem(&old_ref);
    let (new_stem, new_n) = stem(&new_ref);
    if old_stem != new_stem || new_n <= old_n {
        return Err("replacement must be a later round of the same lane".into());
    }
    let gh_repo = flag(args, "--gh-repo").ok_or(USAGE)?;
    lane_repo::verify(&repo, &remote, &gh_host(args), &gh_repo)?;
    refresh(&repo, None, &remote)?;
    for (reference, sha) in [(&old_ref, &old_sha), (&new_ref, &new_sha)] {
        let now = lane_delete::remote_sha(&repo, &remote, reference).map_err(|e| e.to_string())?;
        if now.as_deref() != Some(sha.as_str()) {
            return Err(format!("{reference} is not at {sha} on {remote}"));
        }
    }
    let main = format!("refs/remotes/{remote}/main");
    if !preserved_by(&repo, &main, &old_sha, &new_sha)? {
        return Err("the replacement does not preserve the old branch's work".into());
    }
    let row = serde_json::json!({"batch_key": key, "old_ref": old_ref, "old_sha": old_sha,
        "new_ref": new_ref, "new_sha": new_sha});
    append(&state.join(RECORDS), &format!("{row}\n")).map_err(|e| e.to_string())
}

const RECORDS: &str = "lane-replacements.jsonl";

pub(super) fn replacements(state: &Path) -> Result<Vec<Replacement>, String> {
    match std::fs::read_to_string(state.join(RECORDS)) {
        Ok(text) => text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).map_err(|e| e.to_string()))
            .collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.to_string()),
    }
}
