//! Read the active release receipt and verify the installed binaries.
use super::{
    binary_dir, git, object_id, reader_readback, restart_plan, stamp_path, state_path,
    verify_installed, Env, ReleaseReceipt, ReleaseStamp, ARTIFACT_RECEIPT_ENV,
};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::Path,
};

/// Choose observations independently of the installed artifact contract.
#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
pub(super) enum Readback {
    Full,
    Receipted { preview: bool },
    Artifacts,
}

/// Verify the activated checkout, release stamp and installed executable digests.
pub(super) fn readback(
    repo: &Path,
    expected: &str,
    home: &Path,
    keeper: bool,
    scope: Readback,
) -> io::Result<serde_json::Value> {
    readback_with(repo, expected, home, keeper, scope, true)
}

/// Verify with this CLI's decoder while serving a candidate request.
pub(super) fn readback_local(
    repo: &Path,
    expected: &str,
    home: &Path,
    keeper: bool,
    scope: Readback,
) -> io::Result<serde_json::Value> {
    readback_with(repo, expected, home, keeper, scope, false)
}

/// A release that ships the controller CLI or the spawner must record that program.
fn require_artifacts(repo: &Path, head: &str, receipt: &ReleaseReceipt) -> io::Result<()> {
    for (package, program) in [("plangraph-cli", "plangraph"), ("pg-spawnd", "pg-spawnd")] {
        let manifest = format!("rust/{package}/Cargo.toml");
        if git(repo, &["ls-tree", "--name-only", head, "--", &manifest])? == manifest
            && !receipt.binaries.contains_key(&super::executable(program))
        {
            return Err(io::Error::other(format!(
                "release receipt lacks the artifact {program}"
            )));
        }
    }
    Ok(())
}

/// Verify the artifact envelope before selecting the decoder that owns the manifest.
fn readback_with(
    repo: &Path,
    expected: &str,
    home: &Path,
    keeper: bool,
    scope: Readback,
    handoff: bool,
) -> io::Result<serde_json::Value> {
    if !object_id(expected) {
        return Err(io::Error::other("expected a full checkout commit ID"));
    }
    let state = state_path(home);
    let lock = fs::File::open(state.join("release-install.lock"))?;
    lock.try_lock_shared()
        .map_err(|err| io::Error::other(format!("release install lock: {err}")))?;
    let release = ReleaseStamp::from_repo(repo)?;
    let head = &release.head;
    let tree = &release.rust_tree;
    if head != expected {
        return Err(io::Error::other(
            "checkout HEAD differs from the requested commit",
        ));
    }
    let stamp = stamp_path(&state, keeper);
    let mut stamp_file = fs::File::open(&stamp)?;
    let mut stamped_tree = String::new();
    stamp_file.read_to_string(&mut stamped_tree)?;
    if stamped_tree.trim() != tree {
        return Err(io::Error::other(
            "release stamp differs from the checkout Rust tree",
        ));
    }
    let receipt = ReleaseReceipt::load(&stamp, &release)?;
    require_artifacts(repo, head, &receipt)?;
    verify_installed(&binary_dir(home), &receipt)?;
    if handoff {
        if let Some(result) =
            super::rollout_handoff::verify(repo, home, &release, keeper, scope, &receipt)?
        {
            return Ok(result);
        }
    }
    if matches!(
        scope,
        Readback::Full | Readback::Artifacts | Readback::Receipted { .. }
    ) {
        super::claude_hooks::verify(repo, expected, home)?;
    }
    if matches!(scope, Readback::Full | Readback::Receipted { .. }) {
        super::units::verify(
            repo,
            &release,
            home,
            &receipt.units,
            matches!(scope, Readback::Receipted { .. }),
        )?;
    }
    if git(repo, &["rev-parse", "HEAD"])? != *head {
        return Err(io::Error::other(
            "checkout HEAD moved during release readback",
        ));
    }
    let (process_reader_current, process_reader_artifact_current) = reader_readback(
        matches!(
            scope,
            Readback::Full | Readback::Receipted { preview: false }
        ),
        |_live| {
            #[cfg(target_os = "linux")]
            {
                Ok(super::process_reader::current(home, &receipt, _live))
            }
            #[cfg(not(target_os = "linux"))]
            {
                Ok(None)
            }
        },
    )?;
    let keeper_restart = super::keeper_activation::attempt(&state)
        .ok()
        .filter(|attempt| attempt.head == *head)
        .map(|attempt| attempt.verified);
    Ok(serde_json::json!({
        "status": "current",
        "keeper_restart_verified": keeper_restart,
        "schema": 1,
        "head": head,
        "build_head": receipt.build_head,
        "activated_head": receipt.activated_head(),
        "rust_tree": tree,
        "installed_at_ms": restart_plan::modified_ms(&stamp_file)?,
        "process_reader_current": process_reader_current,
        "process_reader_artifact_current": process_reader_artifact_current,
        "units": receipt.units,
        "binaries": receipt.binaries.into_iter().map(|(name, artifact)| (name, artifact.sha256)).collect::<BTreeMap<_, _>>(),
    }))
}

/// Fleet artifact probes have a shared deadline and attest binary delivery.
fn artifact_receipt_only() -> bool {
    std::env::var_os(ARTIFACT_RECEIPT_ENV).is_some_and(|value| value == "1")
}

/// Run the read-only release inspection from the host-sync CLI.
pub(in crate::host_sync) fn check(args: &[OsString]) -> i32 {
    let (repo, head, keeper) = match args {
        [repo, head] => (repo, head, false),
        [repo, head, flag] if flag == "--with-keeper-backup" => (repo, head, true),
        _ => {
            eprintln!(
                "usage: host-sync --check-release REPO HEAD|--current [--with-keeper-backup]"
            );
            return 2;
        }
    };
    let scope = if artifact_receipt_only() {
        Readback::Artifacts
    } else {
        Readback::Full
    };
    let env = Env::from_process();
    let result = env
        .home
        .zip(head.to_str())
        .ok_or_else(|| io::Error::other("HOME and a full checkout commit ID are required"))
        .and_then(|(home, head)| {
            let repo = Path::new(repo);
            let receipt = if head == "--current" {
                current_readback(repo, &home, keeper, scope)
            } else {
                readback(repo, head, &home, keeper, scope)
            }?;
            super::rollout::check_mirrors(repo, &home, env.xdg_config_home.as_deref())?;
            Ok(receipt)
        });
    match result {
        Ok(receipt) => {
            println!("{receipt}");
            0
        }
        Err(error) => {
            eprintln!("FAIL release readback: {error}");
            1
        }
    }
}

/// Read back either installed release profile at the current checkout's commit.
pub(super) fn current_readback(
    repo: &Path,
    home: &Path,
    keeper: bool,
    scope: Readback,
) -> io::Result<serde_json::Value> {
    let head = git(repo, &["rev-parse", "HEAD"])?;
    readback(repo, &head, home, keeper, scope).or_else(|error| {
        if keeper || error.kind() == io::ErrorKind::TimedOut {
            Err(error)
        } else {
            readback(repo, &head, home, true, scope)
        }
    })
}
