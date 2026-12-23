//! Installed programs that are not a build of the current main.
use super::{repo::checkout, Context, Observation, Severity, Signal};
use crate::deploy_manifest::stamp::{sha256_file, ReleaseReceipt, ReleaseStamp};
use crate::deploy_manifest::Manifest;
use crate::host_sync::release::{binary_dir, stamp_path};
use pg_worker_core::host_command;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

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

/// The receipt of this host's last release install. Both profiles install into one directory,
/// so the receipt that was written last speaks for it; a program that only the other profile
/// installs, and that is still there, is taken from the other receipt.
fn receipt(ctx: &Context<'_>) -> Result<Option<ReleaseReceipt>, String> {
    let state = state_dir(ctx);
    let written = |keeper| {
        let path = stamp_path(&state, keeper).with_extension("json");
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    };
    let read = |keeper| match ReleaseReceipt::read(&stamp_path(&state, keeper)) {
        Ok(receipt) => Ok(Some(receipt)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("release receipt unreadable: {error}")),
    };
    let last = written(true) > written(false);
    let Some(mut receipt) = read(last)? else {
        return Ok(None);
    };
    let installed = binary_dir(ctx.home);
    for (name, artifact) in read(!last)?.into_iter().flat_map(|other| other.binaries) {
        if !matches!(installed.join(&name).try_exists(), Ok(false)) {
            receipt.binaries.entry(name).or_insert(artifact);
        }
    }
    Ok(Some(receipt))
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
    ReleaseStamp::from_revision(repo, head)
        .map_err(|error| format!("main of the remote is not in the checkout: {error}"))
}

fn warning(subject: &str, summary: &str, evidence: Value) -> Signal {
    let mut signal = Signal::new(subject, Severity::Warn, summary);
    signal.evidence = evidence;
    signal
}

/// Compare the receipt with main and each receipted program with the file that is installed.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let installed = binary_dir(ctx.home);
    // Asked before the lock: a release install must not wait for the network.
    let repo: &Path = &checkout(ctx);
    let main = main_stamp(repo);
    // An install holds this lock while programs and receipt disagree.
    let _settled = match std::fs::File::open(state_dir(ctx).join("release-install.lock")) {
        Ok(lock) => {
            lock.try_lock_shared()
                .map_err(|error| format!("a release install is running: {error}"))?;
            Some(lock)
        }
        Err(_) => None,
    };
    let Some(receipt) = receipt(ctx)? else {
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
    let other_inputs = |release: &str| release != main.digest;
    if receipt.rust_tree != main.rust_tree
        || (receipt.binaries.values()).any(|artifact| other_inputs(&artifact.release_stamp))
    {
        signals.push(warning(
            "older-than-main",
            "installed programs are older than main: their source or deploy inputs differ",
            json!({"installed_head":receipt.activated_head(), "main_head":main.head}),
        ));
    }
    let manifest = Manifest::load_from_repo(repo)?;
    let mut unreadable = Vec::new();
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
                        "released_head":receipt.build_head}),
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
