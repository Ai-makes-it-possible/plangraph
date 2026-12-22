//! Build the interface of the verified tree once per content and keep the last good build.

#[path = "web_folder.rs"]
mod folder;
#[path = "web_jail.rs"]
mod jail;

use super::{
    web_check,
    web_release::{self, Files},
    web_source,
};
use jail::{Failure, Jail};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs, io,
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Everything npm takes from the service, and how long one build may take.
pub(super) struct Npm {
    pub path: OsString,
    pub sha: String,
    pub limit: Duration,
    /// The bubblewrap program.
    pub bwrap: PathBuf,
    /// The service's `HOME`, which no jail may contain.
    pub home: PathBuf,
    /// The home the user database names for the account, which no jail may contain either.
    pub account_home: Option<PathBuf>,
}

/// Why the interface of this tree could not be built. `failed` is false when it has none.
pub(super) struct Fault {
    pub key: String,
    pub reason: String,
    pub failed: bool,
}

/// Names the build that the last publication could use.
const LAST: &str = "last";
/// Holds the source that last failed to build, and why; its age says when.
const FAILED: &str = "failed";
const RETRY_AFTER: Duration = Duration::from_secs(3600);
/// Never part of the build: its outputs, and tests with their invented data.
const UNBUILT: [&str; 3] = ["node_modules", "dist", "tests"];

/// The interface to serve: the build of `source`, else the last good one, else none.
/// The caller holds the publication lock.
pub(super) fn interface(
    cache: &Path,
    source: &Path,
    npm: &Npm,
) -> io::Result<(Option<Files>, Option<Fault>)> {
    fs::create_dir_all(cache)?;
    folder::sweep(&npm.bwrap, cache)?;
    let mut tree = Files::new();
    web_source::tree(source, "", &UNBUILT[..2], "ui", &mut tree)?;
    let fault = if tree.contains_key("package-lock.json") {
        let hash = digest(&tree);
        if let Some(built) = kept_build(&cache.join(&hash))? {
            remember(cache, &hash)?;
            return Ok((Some(built), None));
        }
        tree.retain(|name, _| !name.starts_with("tests/"));
        let built = match recent_failure(cache, &hash) {
            Some(reason) => Err(Failure::Build(reason)),
            None => build(cache, &hash, &tree, npm).inspect_err(|failure| {
                let Failure::Build(reason) = failure else {
                    return;
                };
                let record = format!("{hash}\n{reason}");
                if let Err(error) = crate::atomic::write(&cache.join(FAILED), record.as_bytes()) {
                    eprintln!(
                        "live-page: cannot record the failed build ({})",
                        error.kind()
                    );
                }
            }),
        };
        match built {
            Ok(built) => {
                remember(cache, &hash)?;
                return Ok((Some(built), None));
            }
            Err(Failure::Build(reason)) => Fault {
                key: hash,
                reason,
                failed: true,
            },
            // One alert for as long as the host is at fault, whatever the source.
            Err(Failure::Host(reason)) => Fault {
                key: "no-jail".into(),
                reason,
                failed: true,
            },
        }
    } else {
        Fault {
            key: "no-interface".into(),
            reason: "the verified tree holds no interface (ui/package-lock.json)".into(),
            failed: false,
        }
    };
    let last = fs::read_to_string(cache.join(LAST))
        .ok()
        .filter(|name| name.bytes().all(|byte| byte.is_ascii_hexdigit()) && !name.is_empty());
    let built = match last {
        Some(name) => kept_build(&cache.join(name))?,
        None => None,
    };
    Ok((built, Some(fault)))
}

/// Why this source failed, while it is too soon to try it again.
fn recent_failure(cache: &Path, hash: &str) -> Option<String> {
    let path = cache.join(FAILED);
    let age = fs::metadata(&path).ok()?.modified().ok()?.elapsed().ok()?;
    let record = fs::read_to_string(path).ok()?;
    let (failed, reason) = record.split_once('\n')?;
    (age < RETRY_AFTER && failed == hash).then(|| reason.to_owned())
}

/// Name a source tree by its file names and contents.
fn digest(tree: &Files) -> String {
    let mut hash = Sha256::new();
    for (name, bytes) in tree {
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    format!("{:x}", hash.finalize())
}

/// A kept build that still passes the check of a fresh one; any other counts as absent.
fn kept_build(root: &Path) -> io::Result<Option<Files>> {
    let mut files = Files::new();
    web_source::tree(root, "", &[], "ui build", &mut files)?;
    Ok(web_check::refusal(&files).is_none().then_some(files))
}

/// Keep this build as the last good one and drop the others.
fn remember(cache: &Path, hash: &str) -> io::Result<()> {
    crate::atomic::write(&cache.join(LAST), hash.as_bytes())?;
    for entry in fs::read_dir(cache)? {
        let entry = entry?;
        let name = entry.file_name();
        // The sweep has seen to build folders; one that stayed is no reason to stop here.
        let leftover = name.to_string_lossy().starts_with(web_release::TEMPORARY);
        if entry.file_type()?.is_dir() && name != hash && !leftover {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

/// A build folder, removed when it goes, whatever rights the build left on it.
struct Scratch<'a>(tempfile::TempDir, &'a Path);

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        folder::discard_or_report(self.1, self.0.path());
    }
}

/// Build in a private copy, so that no export can change the sources underneath.
fn build(cache: &Path, hash: &str, tree: &Files, npm: &Npm) -> Result<Files, Failure> {
    let fail = |what: &str, error: io::Error| Failure::Build(format!("{what} ({})", error.kind()));
    // Real paths: the jail binds each folder under the name npm is told.
    let cache = &fs::canonicalize(cache).map_err(|error| fail("no build folder", error))?;
    let state = cache.parent().unwrap_or(cache);
    let Some(account_home) = &npm.account_home else {
        return Err(Failure::Host(
            "the user database names no home for the account".into(),
        ));
    };
    let tool = jail::find(&npm.path, &[&npm.home, account_home, state])?;
    let scratch = tempfile::Builder::new()
        .prefix(web_release::TEMPORARY)
        .tempdir_in(cache)
        .map(|folder| Scratch(folder, &npm.bwrap))
        .map_err(|error| fail("no build folder", error))?;
    let work = scratch.0.path().join("ui");
    fs::create_dir(&work).map_err(|error| fail("no build folder", error))?;
    web_release::write(&work, tree).map_err(|error| fail("cannot copy ui", error))?;
    let (home, packages) = own_folders(&npm.bwrap, cache)?;
    let jail = Jail {
        bwrap: &npm.bwrap,
        tool: &tool,
        work,
        home,
        packages,
        path: &npm.path,
        sha: &npm.sha,
    };
    let deadline = Instant::now() + npm.limit;
    jail.probe(npm.limit)?;
    for (args, network) in [
        (["ci", "--ignore-scripts"], true),
        (["run", "build"], false),
    ] {
        // A jail that no longer starts is the host's fault, whatever npm ran into.
        if let Err(reason) = run(cache, &jail, &args, network, deadline) {
            jail.probe(npm.limit)?;
            return Err(Failure::Build(reason));
        }
    }
    let mut built = Files::new();
    web_source::tree(&jail.work.join("dist"), "", &[], "ui build", &mut built)
        .map_err(|error| fail("unusable build output", error))?;
    if let Some(reason) = web_check::refusal(&built) {
        return Err(Failure::Build(reason));
    }
    let staged = scratch.0.path().join("out");
    fs::create_dir(&staged).map_err(|error| fail("cannot keep the build", error))?;
    web_release::write(&staged, &built)
        .and_then(|()| web_release::sync(&staged))
        .map_err(|error| fail("cannot keep the build", error))?;
    let kept = cache.join(hash);
    if kept.exists() {
        fs::remove_dir_all(&kept).map_err(|error| fail("cannot keep the build", error))?;
    }
    fs::rename(staged, kept).map_err(|error| fail("cannot keep the build", error))?;
    Ok(built)
}

/// npm's home, empty for every build, and its package cache, both beside the state file.
/// Neither may be a link: the jail would open what it points at.
fn own_folders(bwrap: &Path, cache: &Path) -> Result<(PathBuf, PathBuf), Failure> {
    let home = cache.with_file_name("npm-home");
    let packages = cache.with_file_name("npm-cache");
    // SAFETY: geteuid cannot fail.
    let account = unsafe { libc::geteuid() };
    folder::refuse_foreign(&home, account)?;
    folder::refuse_foreign(&packages, account)?;
    let made = || -> io::Result<()> {
        match folder::discard(bwrap, &home) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700).create(&home)?;
        builder.recursive(true).create(&packages)
    };
    made().map_err(|error| Failure::Host(format!("no home for npm ({})", error.kind())))?;
    Ok((home, packages))
}

/// One npm step in the jail at low priority. The time limit ends the whole jail.
/// Its output can hold registry credentials, so it goes to a private file and into no message.
fn run(
    cache: &Path,
    jail: &Jail,
    args: &[&str],
    network: bool,
    deadline: Instant,
) -> Result<(), String> {
    let step = format!("npm {}", args.join(" "));
    let mut command = jail.command(network, &jail.tool.program, args);
    // SAFETY: setpriority is async-signal-safe and touches only the new child.
    unsafe {
        command.pre_exec(|| {
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            Ok(())
        });
    }
    let left = deadline.saturating_duration_since(Instant::now());
    let output = pg_worker_core::host_command::capture_task(&mut command, left).map_err(
        |error| match error.kind() {
            io::ErrorKind::TimedOut => format!("{step} did not end in time"),
            kind => format!("{step} could not run ({kind})"),
        },
    )?;
    if output.status.success() {
        return Ok(());
    }
    let log = [output.stdout, output.stderr].concat();
    let _ = crate::atomic::write(&cache.join("failed.log"), &log);
    Err(format!("{step} failed ({})", output.status))
}
