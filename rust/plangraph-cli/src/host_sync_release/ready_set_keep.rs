//! Keep the programs of a release on the canary for the hosts that do not compile, and serve them.
use super::ready_set::format::{c_library, check_identity, Index, INDEX};
use super::ready_set::{programs, registry};
use super::{
    binary_dir, executable, publish, rollout_handoff, stamp_path, state_path, Env, ReleaseReceipt,
    ReleaseStamp,
};
use crate::deploy_manifest::stamp::object_id;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

/// A receiving host reads one file of a kept set from the canary's standard output.
pub(in crate::host_sync) const ARG: &str = "--release-set";
/// Enough for a host that is a few releases behind its canary.
const KEPT: usize = 3;

/// Where the sets lie, one directory per revision.
fn sets(home: &Path) -> PathBuf {
    state_path(home).join("release-sets")
}

/// Whether any host of the fleet installs sets.
fn has_receivers(home: &Path) -> io::Result<bool> {
    Ok(registry(home)?.is_some_and(|registry| {
        registry["hosts"]
            .as_array()
            .is_some_and(|hosts| hosts.iter().any(|host| host["build"] == "receive"))
    }))
}

/// Copy the installed programs of `sha` into its set, building those only other hosts install.
pub(super) fn keep(repo: &Path, home: &Path, sha: &str, keeper: bool) -> io::Result<()> {
    if !has_receivers(home)? {
        return Ok(());
    }
    let destination = sets(home).join(sha);
    let release = ReleaseStamp::from_revision(repo, sha)?;
    let installed = ReleaseReceipt::load(&stamp_path(&state_path(home), keeper), &release)?;
    if installed.activated_head() != release.head {
        return Err(io::Error::other("the installed release is not this one"));
    }
    // A receiving Keeper host also needs programs this canary's own release may leave out.
    let mut absent = programs(repo, sha, home, true)?;
    absent.retain(|(_, name)| !installed.binaries.contains_key(&executable(name)));
    if covers(&destination, &installed, &absent) {
        return prune(home, &destination);
    }
    fs::create_dir_all(sets(home))?;
    let staging = tempfile::Builder::new()
        .prefix(".staging-")
        .tempdir_in(sets(home))?;
    let mut digests = BTreeMap::new();
    // All that is installed goes in: a newer release's CLI installs hooks this one cannot list.
    for (name, record) in &installed.binaries {
        let copy = staging.path().join(name);
        let digest = publish(&binary_dir(home).join(name), &copy, Some(&record.sha256))?;
        digests.insert(name.clone(), digest);
    }
    if !absent.is_empty() {
        let built =
            rollout_handoff::stage_build(repo, home, staging.path(), &release, |_, _| Ok(absent))?;
        digests.extend(
            built
                .binaries
                .into_iter()
                .map(|(name, record)| (name, record.sha256)),
        );
    }
    let index = Index {
        schema: 1,
        head: release.head,
        target: env!("PLANGRAPH_TARGET").into(),
        c_library: c_library(),
        programs: digests,
    };
    fs::write(staging.path().join(INDEX), serde_json::to_vec(&index)?)?;
    if destination.exists() {
        fs::remove_dir_all(&destination)?;
    }
    fs::rename(staging.path(), &destination)?;
    prune(home, &destination)
}

/// Older canaries may have kept only the programs their own CLI could list.
fn covers(destination: &Path, installed: &ReleaseReceipt, absent: &[super::plan::Binary]) -> bool {
    let Ok(bytes) = fs::read(destination.join(INDEX)) else {
        return false;
    };
    let Ok(index) = serde_json::from_slice::<Index>(&bytes) else {
        return false;
    };
    check_identity(&index, installed.activated_head()).is_ok()
        && installed
            .binaries
            .iter()
            .all(|(name, record)| index.programs.get(name) == Some(&record.sha256))
        && absent
            .iter()
            .all(|(_, name)| index.programs.contains_key(&executable(name)))
        && index
            .programs
            .keys()
            .all(|name| super::is_executable(&destination.join(name)))
}

/// Retain the set being served for this release and the two newest other sets.
fn prune(home: &Path, current: &Path) -> io::Result<()> {
    let mut kept = Vec::new();
    for entry in fs::read_dir(sets(home))? {
        let entry = entry?;
        if entry.path() != current && entry.file_name().to_str().is_some_and(object_id) {
            kept.push((entry.metadata()?.modified()?, entry.path()));
        }
    }
    kept.sort();
    for (_, path) in kept.iter().rev().skip(KEPT - 1) {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

/// Write the index of the set of `sha`, or one program it names, to `output`.
fn send(home: &Path, sha: &str, name: Option<&str>, output: &mut impl Write) -> io::Result<()> {
    if !object_id(sha) {
        return Err(io::Error::other("not a full revision"));
    }
    let set = sets(home).join(sha);
    let mut file = match name {
        None => File::open(set.join(INDEX))?,
        Some(name) => {
            let index: Index = serde_json::from_slice(&fs::read(set.join(INDEX))?)?;
            if !index.programs.contains_key(name) {
                return Err(io::Error::other("the set has no such program"));
            }
            File::open(set.join(name))?
        }
    };
    io::copy(&mut file, output)?;
    output.flush()
}

/// Answer a receiving host that reads a set over SSH.
pub(in crate::host_sync) fn serve(args: &[OsString]) -> i32 {
    let words: Option<Vec<_>> = args.iter().map(|arg| arg.to_str()).collect();
    let result = match (words.as_deref(), Env::from_process().home) {
        (Some([sha]), Some(home)) => send(&home, sha, None, &mut io::stdout().lock()),
        (Some([sha, name]), Some(home)) => send(&home, sha, Some(name), &mut io::stdout().lock()),
        _ => {
            eprintln!("usage: host-sync --release-set FULL_HEAD [PROGRAM]");
            return 2;
        }
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("release set: {error}");
            1
        }
    }
}
