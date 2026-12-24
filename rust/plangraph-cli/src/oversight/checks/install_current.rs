//! Installed programs that are not a build of the current main.
use super::{repo::checkout, Context, Observation, Severity, Signal};
use crate::deploy_manifest::stamp::{sha256_file, ArtifactRecord, ReleaseReceipt, ReleaseStamp};
use crate::deploy_manifest::Manifest;
use crate::host_sync::release::{binary_dir, stamp_path};
use pg_worker_core::host_command;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

pub(in crate::oversight) const ID: &str = "install.current";
/// The program every host that takes runs needs.
const SPAWNER: &str = "pg-spawnd";

/// Where the release installer keeps its receipts.
fn state_dir(ctx: &Context<'_>) -> PathBuf {
    let state = ctx.env.get("XDG_STATE_HOME").filter(|dir| !dir.is_empty());
    state
        .map_or_else(|| ctx.home.join(".local/state"), PathBuf::from)
        .join("plangraph")
}

/// When each profile's receipt was last written, the Keeper profile first.
fn written(state: &Path) -> [Option<SystemTime>; 2] {
    [true, false].map(|keeper| {
        let path = stamp_path(state, keeper).with_extension("json");
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    })
}

struct Released {
    receipt: ReleaseReceipt,
    /// The build head of each program that was taken from the other profile's receipt.
    older: BTreeMap<String, String>,
    /// Why the other profile's receipt could not be read.
    gap: Option<String>,
}

/// The receipt of this host's last release install. Both profiles install into one directory,
/// so the receipt that was written last speaks for it; a program that only the other profile
/// installs, and that is still there, is taken from the other receipt.
fn receipt(ctx: &Context<'_>) -> Result<Option<Released>, String> {
    let state = state_dir(ctx);
    let read = |keeper| match ReleaseReceipt::read(&stamp_path(&state, keeper)) {
        Ok(receipt) => Ok(Some(receipt)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("release receipt unreadable: {error}")),
    };
    let [keeper, worker] = written(&state);
    let last = keeper > worker;
    let Some(mut receipt) = read(last)? else {
        return Ok(None);
    };
    let installed = binary_dir(ctx.home);
    let (other, gap) = match read(!last) {
        Ok(other) => (other, None),
        Err(error) => (None, Some(error)),
    };
    let mut older = BTreeMap::new();
    if let Some(other) = other {
        for (name, artifact) in other.binaries {
            let there = !matches!(installed.join(&name).try_exists(), Ok(false));
            if there && !receipt.binaries.contains_key(&name) {
                older.insert(name.clone(), other.build_head.clone());
                receipt.binaries.insert(name, artifact);
            }
        }
    }
    Ok(Some(Released {
        receipt,
        older,
        gap,
    }))
}

/// Ask the remote for main: a tracking ref is only as new as the last fetch that worked.
fn main_stamp(repo: &Path) -> Result<ReleaseStamp, String> {
    let mut command = Command::new("git");
    command
        .current_dir(repo)
        .args(["ls-remote", "--exit-code", "origin", "refs/heads/main"])
        .stdin(Stdio::null());
    let output = host_command::capture(&mut command, Duration::from_secs(30))
        .map_err(|error| format!("main of the remote unreadable: {error}"))?;
    let listing = String::from_utf8_lossy(&output.stdout);
    let head = listing.split_whitespace().next();
    let head = head
        .filter(|_| output.status.success())
        .ok_or("main of the remote unreadable")?;
    // The error quotes git's own output, which is not passed on.
    ReleaseStamp::from_revision(repo, head)
        .map_err(|_| "main of the remote is not in the checkout".into())
}

fn warning(subject: &str, summary: &str, evidence: Value) -> Signal {
    let mut signal = Signal::new(subject, Severity::Warn, summary);
    signal.evidence = evidence;
    signal
}

/// Compare the receipt with main and each receipted program with the file that is installed.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let repo: &Path = &checkout(ctx);
    let state = state_dir(ctx);
    // An install that ends while the remote is asked may have brought a newer main: ask again.
    for _ in 0..2 {
        let before = written(&state);
        // Asked before the lock: a release install must not wait for the network.
        let main = main_stamp(repo);
        // An install holds this lock while programs and receipt disagree.
        let _settled = match std::fs::File::open(state.join("release-install.lock")) {
            Ok(lock) => {
                lock.try_lock_shared()
                    .map_err(|error| format!("a release install is running: {error}"))?;
                Some(lock)
            }
            Err(_) => None,
        };
        if written(&state) == before {
            return compare(ctx, repo, main);
        }
    }
    Err("the release receipt changed again while main was asked".into())
}

fn compare(
    ctx: &Context<'_>,
    repo: &Path,
    main: Result<ReleaseStamp, String>,
) -> Result<Observation, String> {
    let installed = binary_dir(ctx.home);
    let Some(Released {
        receipt,
        older,
        gap,
    }) = receipt(ctx)?
    else {
        // A host without the spawner and without a receipt installs no release.
        if ctx.probe.stat(&installed.join(SPAWNER))?.is_none() {
            return Ok(Observation {
                signals: Vec::new(),
                data: Value::Null,
                complete: true,
                blind: None,
            });
        }
        return Err("no release receipt: the source of the installed pg-spawnd is unknown".into());
    };
    let main = main?;
    let mut signals = Vec::new();
    let stale = |artifact: &ArtifactRecord| artifact.release_stamp != main.digest;
    let own_stale = receipt.rust_tree != main.rust_tree
        || (receipt.binaries.iter())
            .any(|(name, artifact)| !older.contains_key(name) && stale(artifact));
    let older_stale = (receipt.binaries.iter())
        .filter(|(_, artifact)| stale(artifact))
        .find_map(|(name, _)| older.get(name));
    if own_stale || older_stale.is_some() {
        let head = older_stale.filter(|_| !own_stale);
        signals.push(warning(
            "older-than-main",
            "installed programs are older than main: their source or deploy inputs differ",
            json!({"installed_head":head.map_or(receipt.activated_head(), String::as_str),
                "main_head":main.head}),
        ));
    }
    let manifest = Manifest::load_from_repo(repo)?;
    let mut unreadable: Vec<String> = gap.into_iter().collect();
    for (name, artifact) in &receipt.binaries {
        let released = installed.join(name);
        // The other places this host runs the program from, when they exist.
        let others = manifest
            .binary
            .iter()
            .filter(|entry| entry.bin == *name)
            .flat_map(|entry| entry.install_paths_on(ctx.roles))
            .map(|path| match path.strip_prefix("~/") {
                Some(relative) => ctx.home.join(relative),
                None => PathBuf::from(path),
            })
            .filter(|path| *path != released && !matches!(path.try_exists(), Ok(false)));
        for path in std::iter::once(released.clone()).chain(others) {
            let subject = if path == released {
                name.clone()
            } else {
                path.display().to_string()
            };
            match sha256_file(&path) {
                Ok(found) if found == artifact.sha256 => {}
                Ok(found) => signals.push(warning(
                    &subject,
                    &format!("installed {subject} differs from the released build"),
                    json!({"sha256":found, "released_sha256":artifact.sha256,
                        "released_head":older.get(name).unwrap_or(&receipt.build_head)}),
                )),
                Err(error) => unreadable.push(error),
            }
        }
    }
    Ok(Observation {
        signals,
        data: Value::Null,
        complete: unreadable.is_empty(),
        blind: (!unreadable.is_empty()).then(|| unreadable.join(" | ")),
    })
}

#[cfg(test)]
#[path = "install_current_tests.rs"]
mod tests;
