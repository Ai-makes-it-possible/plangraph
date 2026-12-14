//! Advance source checkouts after the host has activated the approved main revision.
use super::super::refresh_main::{fetch_main_with, verify_current};
use super::{health_checks, Cycle};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Checkout {
    root: PathBuf,
    git: Option<PathBuf>,
}

pub(super) type Checkouts = BTreeMap<String, Checkout>;

/// Validate names and executable paths before the rollout can change a checkout.
pub(super) fn validate(
    checkouts: &Checkouts,
    primary: &Path,
    safe_name: impl Fn(&str) -> bool,
) -> Result<(), String> {
    for (name, checkout) in checkouts {
        if !safe_name(name)
            || !checkout.root.is_absolute()
            || checkout.root == primary
            || checkout.git.as_ref().is_some_and(|git| !git.is_absolute())
        {
            return Err("checkout_mirrors need safe names, separate absolute roots and absolute Git executables".into());
        }
    }
    Ok(())
}

/// Sync each mirror independently and verify the primary before reporting a current cycle.
pub(super) fn sync(cycle: &mut Cycle<'_>) -> Result<(), String> {
    cycle.step = "checkout-mirrors";
    let revision = &cycle.sha;
    let mut failures = Vec::new();
    for (name, checkout) in &cycle.config.checkout_mirrors {
        match advance(checkout, revision) {
            Ok(behind) => {
                let status = if behind == 0 { "current" } else { "advanced" };
                println!("CHECKOUT {name} {status} behind={behind} head={revision}");
            }
            Err(error) => failures.push(format!("{name}: {error}")),
        }
    }
    if !failures.is_empty() {
        return Err(failures.join(" | "));
    }
    cycle.step = "freshness";
    verify_current(&cycle.config.repo, revision).map_err(|error| error.to_string())
}

/// Fast-forward clean main to the approved revision only if the mirror tracks that revision.
fn advance(checkout: &Checkout, revision: &str) -> Result<u64, String> {
    let program = checkout
        .git
        .as_deref()
        .map(Path::as_os_str)
        .unwrap_or(OsStr::new("git"));
    let git = |args: &[&str]| {
        health_checks::command(&checkout.root, program, args).map(|out| out.trim().to_owned())
    };
    if !git(&["rev-parse", "--show-prefix"])?.is_empty() {
        return Err("configured path is inside a checkout".into());
    }
    if git(&["symbolic-ref", "--quiet", "HEAD"])? != "refs/heads/main" {
        return Err("checkout must be on main".into());
    }
    let tip = fetch_main_with(|args| git(args).map_err(io::Error::other))
        .map_err(|error| error.to_string())?;
    if tip != revision {
        return Err(format!("origin/main is {tip}, expected {revision}"));
    }
    let head = git(&["rev-parse", "HEAD"])?;
    git(&["merge-base", "--is-ancestor", &head, revision])
        .map_err(|_| format!("checkout at {head} cannot fast-forward to {revision}"))?;
    let behind = git(&["rev-list", "--count", &format!("{head}..{revision}")])?
        .parse::<u64>()
        .map_err(|_| "Git returned an invalid drift count")?;
    if !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
        return Err(format!("tracked local changes at {head}, behind={behind}"));
    }
    if behind != 0 {
        git(&["merge", "--ff-only", "--no-autostash", revision])?;
    }
    if git(&["rev-parse", "HEAD"])? != revision
        || git(&["rev-parse", "refs/remotes/origin/main"])? != revision
    {
        return Err(format!(
            "checkout or origin/main moved while syncing {revision}"
        ));
    }
    Ok(behind)
}
