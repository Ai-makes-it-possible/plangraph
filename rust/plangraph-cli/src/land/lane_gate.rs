//! `plangraph lane-cleanup delete-gate REMOTE REF SHA`: the pre-push hook's second door for one
//! deleted branch, over the same checks as the delete door plus the site's protected names.
use super::lane_cleanup::home_dir;
use crate::site::config::SiteConfig;
use pg_worker_core::lane_delete::{self, RECORD_ENV};
use std::path::Path;

fn check(record: &Path, remote: &str, reference: &str, sha: &str) -> Result<(), &'static str> {
    let site = SiteConfig::load(&home_dir()).map_err(|_| "site config unusable")?;
    let name = reference
        .strip_prefix(lane_delete::BRANCH_PREFIX)
        .unwrap_or(reference);
    if site.lane_cleanup.protects(name) {
        return Err("protected by the site config");
    }
    lane_delete::authorize(Path::new("."), remote, reference, sha, record)
}

/// Prints `true` or `false` and exits 0; the hook refuses on `false` and on every other exit. A
/// delete outside the door (no record named) is refused without a reason.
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
    0
}
