//! Promote the capability-bearing reader from the same landed release as hygiene.
use super::{current_readback, git, state_path, Env, ReleaseReceipt};
use crate::land::{
    deploy_host::{RealSys, Sys},
    deploy_process_reader::{self, READER},
};
use std::{ffi::OsString, fs, io, path::Path};

const BINARY: &str = "pg-process-cwds";
const HYGIENE: &str = "pg-disk-hygiene";

/// Require a checkout on the landed release line before calling the privileged publisher.
fn require_landed(repo: &Path, head: &str) -> io::Result<()> {
    git(
        repo,
        &[
            "merge-base",
            "--is-ancestor",
            head,
            "refs/remotes/origin/main",
        ],
    )
    .map(drop)
    .map_err(|_| {
        io::Error::other("process reader promotion requires a release landed in origin/main")
    })
}

/// Verify the installed reader's identity, with a live protocol probe for explicit checks.
pub(super) fn current(
    home: &Path,
    receipt: &ReleaseReceipt,
    check_reader: bool,
) -> io::Result<Option<bool>> {
    if RealSys.home() != home || !receipt.binaries.contains_key(BINARY) {
        return Ok(None);
    }
    if !Path::new(READER).try_exists()? {
        return Ok(Some(false));
    }
    let check = if check_reader {
        deploy_process_reader::current
    } else {
        deploy_process_reader::artifact_current
    };
    check(&RealSys).map(Some).map_err(io::Error::other)
}

/// Refresh the privileged copy on each host already enrolled by the operator.
pub(super) fn refresh(repo: &Path, home: &Path, receipt: &ReleaseReceipt) -> io::Result<()> {
    if RealSys.home() != home || !Path::new(READER).try_exists()? {
        return Ok(());
    }
    if let Some(artifact) = receipt.binaries.get(BINARY) {
        if !receipt.binaries.contains_key(HYGIENE) {
            return Err(io::Error::other("release receipt is missing disk hygiene"));
        }
        if require_landed(repo, receipt.activated_head()).is_err() {
            println!(
                "RELEASE STAGED process reader head={} awaiting landing",
                receipt.activated_head()
            );
            return Ok(());
        }
        deploy_process_reader::install_from_release(&RealSys, &artifact.sha256)
            .map_err(io::Error::other)?;
        println!(
            "RELEASE VERIFIED process reader head={}",
            receipt.activated_head()
        );
    }
    Ok(())
}

/// Verify the release under its shared lock before initial or operator-assisted promotion.
pub(super) fn promote(repo: &Path, home: &Path) -> io::Result<()> {
    let lock = fs::File::open(state_path(home).join("release-install.lock"))?;
    lock.try_lock_shared().map_err(io::Error::other)?;
    let receipt = current_readback(repo, home, false, false)?;
    let head = receipt["head"]
        .as_str()
        .ok_or_else(|| io::Error::other("release head missing"))?;
    let hashes = &receipt["binaries"];
    let digest = hashes[BINARY]
        .as_str()
        .filter(|_| hashes[HYGIENE].is_string())
        .ok_or_else(|| {
            io::Error::other("release receipt must include the process reader and disk hygiene")
        })?;
    require_landed(repo, head)?;
    deploy_process_reader::install_from_release(&RealSys, digest).map_err(io::Error::other)?;
    println!("RELEASE VERIFIED process reader head={head}");
    Ok(())
}

/// Promote the currently staged release on a host with an authorized privileged command path.
pub(in crate::host_sync) fn run(args: &[OsString]) -> i32 {
    let [repo] = args else {
        eprintln!("usage: host-sync --promote-process-reader REPO");
        return 2;
    };
    match Env::from_process()
        .home
        .ok_or_else(|| io::Error::other("HOME is not set"))
        .and_then(|home| promote(Path::new(repo), &home))
    {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("FAIL release process reader promotion: {error}");
            1
        }
    }
}
