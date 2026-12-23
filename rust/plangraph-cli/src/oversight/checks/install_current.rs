//! Installed programs that are not a build of the current main.
use super::{repo::checkout, Context, Observation, Severity, Signal};
use crate::deploy_manifest::stamp::{sha256_file, ReleaseReceipt, ReleaseStamp};
use crate::host_sync::release::{binary_dir, stamp_path};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(in crate::oversight) const ID: &str = "install.current";
const MAIN: &str = "refs/remotes/origin/main";
/// The program every host that takes runs needs.
const SPAWNER: &str = "pg-spawnd";

/// Where the release installer keeps its receipts.
fn state_dir(ctx: &Context<'_>) -> PathBuf {
    let state = ctx.env.get("XDG_STATE_HOME").filter(|dir| !dir.is_empty());
    state
        .map_or_else(|| ctx.home.join(".local/state"), PathBuf::from)
        .join("plangraph")
}

/// The receipt of this host's last release install, the keeper's own first on a keeper.
fn receipt(ctx: &Context<'_>) -> Result<Option<ReleaseReceipt>, String> {
    let state = state_dir(ctx);
    let keeper = ctx.roles.contains("keeper");
    for keeper in [keeper, !keeper] {
        match ReleaseReceipt::read(&stamp_path(&state, keeper)) {
            Ok(receipt) => return Ok(Some(receipt)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("release receipt unreadable: {error}")),
        }
    }
    Ok(None)
}

fn warning(subject: &str, summary: &str, evidence: Value) -> Signal {
    let mut signal = Signal::new(subject, Severity::Warn, summary);
    signal.evidence = evidence;
    signal
}

/// Compare the receipt with main and each receipted program with the file that is installed.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let installed = binary_dir(ctx.home);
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
    let repo: &Path = &checkout(ctx);
    let main = ReleaseStamp::from_revision(repo, MAIN)
        .map_err(|error| format!("main of the checkout unreadable: {error}"))?;
    let mut signals = Vec::new();
    if receipt.rust_tree != main.rust_tree {
        signals.push(warning(
            "older-than-main",
            "installed programs are older than main: their Rust source differs",
            json!({"installed_head":receipt.activated_head(), "main_head":main.head}),
        ));
    }
    let mut unreadable = Vec::new();
    for (name, artifact) in &receipt.binaries {
        match sha256_file(&installed.join(name)) {
            Ok(found) if found == artifact.sha256 => {}
            Ok(found) => signals.push(warning(
                name,
                &format!("installed {name} differs from the released build"),
                json!({"sha256":found, "released_sha256":artifact.sha256,
                    "released_head":receipt.build_head}),
            )),
            Err(error) => unreadable.push(format!("{name}: {error}")),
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
