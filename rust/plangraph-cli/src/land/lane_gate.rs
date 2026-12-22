//! `plangraph lane-cleanup delete-gate REMOTE REF SHA`: the pre-push hook's authority for one
//! deleted branch. It passes only what the delete door prepared: a deletable branch, a remote
//! marked as the App's, a restore record with this ref and SHA, and the pinned commit.
use crate::site::config::SiteConfig;
use pg_worker_core::lane_delete::{self, run_git, RECORD_ENV};
use std::path::{Path, PathBuf};

fn git_out(args: &[&str]) -> Option<String> {
    let out = run_git(Path::new("."), args, 30).ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn check(record: &Path, remote: &str, reference: &str, sha: &str) -> Result<(), &'static str> {
    if !lane_delete::is_deletable_branch(reference) {
        return Err("not a deletable branch");
    }
    if !lane_delete::valid_sha(sha) || sha.bytes().all(|b| b == b'0') {
        return Err("no exact commit named");
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default();
    let site = SiteConfig::load(&home).map_err(|_| "site config unusable")?;
    let name = reference
        .strip_prefix(lane_delete::BRANCH_PREFIX)
        .unwrap_or(reference);
    if site.lane_cleanup.protects(name) {
        return Err("protected by the site config");
    }
    let mark = format!("remote.{remote}.plangraph-lane-delete");
    if git_out(&["config", "--get", &mark]).as_deref() != Some("app") {
        return Err("the remote is not marked plangraph-lane-delete=app");
    }
    let rows = std::fs::read_to_string(record).map_err(|_| "restore record unreadable")?;
    let recorded = rows.lines().any(|row| {
        let fields: Vec<&str> = row.split('\t').collect();
        fields.len() == 5 && fields[2] == reference && fields[3] == sha
    });
    if !recorded {
        return Err("the restore record does not hold this ref and SHA");
    }
    let pin = format!("{}{sha}^{{commit}}", lane_delete::PIN_PREFIX);
    let pinned = git_out(&["--no-replace-objects", "rev-parse", "--verify", "-q", &pin]);
    if pinned.as_deref() != Some(sha) {
        return Err("the commit is not pinned for a restore");
    }
    Ok(())
}

/// Prints `true` (exit 0) or `false` (exit 1): the hook reads the word. A delete outside the
/// door (no record named) is refused without a reason.
pub(super) fn run(args: &[String]) -> i32 {
    let [remote, reference, sha] = args else {
        return 2;
    };
    let allowed = std::env::var_os(RECORD_ENV)
        .filter(|v| !v.is_empty())
        .is_some_and(
            |record| match check(Path::new(&record), remote, reference, sha) {
                Ok(()) => true,
                Err(why) => {
                    eprintln!("lane-cleanup delete-gate: {why}");
                    false
                }
            },
        );
    println!("{allowed}");
    i32::from(!allowed)
}
