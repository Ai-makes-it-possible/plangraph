//! Read the active release receipt and verify the installed binaries.
use super::{
    binary_dir, git, object_id, reader_readback, restart_plan, stamp_path, state_path,
    verify_installed, Env, ReleaseReceipt, ReleaseStamp, ARTIFACT_RECEIPT_ENV,
};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File},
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
    let _lock = lock_release(home)?;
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
    let _lock = lock_release(home)?;
    readback_with(repo, expected, home, keeper, scope, false)
}

fn lock_release(home: &Path) -> io::Result<File> {
    let lock = File::open(state_path(home).join("release-install.lock"))?;
    lock.try_lock_shared()
        .map_err(|err| io::Error::other(format!("release install lock: {err}")))?;
    Ok(lock)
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
    verify_installed(&binary_dir(home), &receipt)?;
    let controller = super::controller::evidence(&binary_dir(home), &receipt)?;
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
    #[cfg(target_os = "linux")]
    if matches!(scope, Readback::Receipted { .. }) {
        super::live_services::release::check_receipted(home)?;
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
    // The fleet's read is the one Keeper closes on.
    let unit_health = matches!(scope, Readback::Artifacts)
        .then(|| super::receipt_health::observe_host(repo, receipt.activated_head()));
    Ok(serde_json::json!({
        "status": "current",
        "schema": 1,
        "head": head,
        "build_head": receipt.build_head,
        "activated_head": receipt.activated_head(),
        "rust_tree": tree,
        "installed_at_ms": restart_plan::modified_ms(&stamp_file)?,
        "process_reader_current": process_reader_current,
        "process_reader_artifact_current": process_reader_artifact_current,
        "units": receipt.units,
        "unit_health": unit_health,
        "controller": controller,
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
            let keeper =
                super::keeper_backup(&home, keeper.then_some(true)).map_err(io::Error::other)?;
            let _lock = lock_release(&home)?;
            let receipt = if head == "--current" {
                current_readback(repo, &home, keeper, scope)
            } else {
                readback_with(repo, head, &home, keeper, scope, true)
            }?;
            super::rollout::check_mirrors(repo, &home, env.xdg_config_home.as_deref())?;
            #[cfg(target_os = "linux")]
            if matches!(scope, Readback::Full) {
                let observed = receipt["head"]
                    .as_str()
                    .ok_or_else(|| io::Error::other("release readback has no head"))?;
                let manifest = super::unit_plan::release_manifest(repo, observed)?;
                super::live_services::release::check(&manifest, &home)?;
                if git(repo, &["rev-parse", "HEAD"])? != observed {
                    return Err(io::Error::other(
                        "checkout HEAD moved during release readback",
                    ));
                }
            }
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
fn current_readback(
    repo: &Path,
    home: &Path,
    keeper: bool,
    scope: Readback,
) -> io::Result<serde_json::Value> {
    let head = git(repo, &["rev-parse", "HEAD"])?;
    readback_with(repo, &head, home, keeper, scope, true).or_else(|error| {
        if keeper || error.kind() == io::ErrorKind::TimedOut {
            Err(error)
        } else {
            readback_with(repo, &head, home, true, scope, true)
        }
    })
}
