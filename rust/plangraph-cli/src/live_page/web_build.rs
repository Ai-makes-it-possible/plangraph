//! Build the interface of the verified tree once per content and keep the last good build.

use super::{
    web_check,
    web_release::{self, Files},
    web_source,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs, io,
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Everything npm takes from the service, and how long one build may take.
pub(super) struct Npm {
    pub path: OsString,
    pub sha: String,
    pub limit: Duration,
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
    web_release::sweep(cache, web_release::TEMPORARY)?;
    let mut tree = Files::new();
    web_source::tree(source, "", &UNBUILT[..2], "ui", &mut tree)?;
    let fault = if tree.contains_key("package-lock.json") {
        let hash = digest(&tree);
        if let Some(built) = dist(&cache.join(&hash))? {
            remember(cache, &hash)?;
            return Ok((Some(built), None));
        }
        tree.retain(|name, _| !name.starts_with("tests/"));
        let built = match recent_failure(cache, &hash) {
            Some(reason) => Err(reason),
            None => build(cache, &hash, &tree, npm).inspect_err(|reason| {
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
            Err(reason) => Fault {
                key: hash,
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
        Some(name) => dist(&cache.join(name))?,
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

/// The start page and its assets. Anything else a build leaves is not served.
fn dist(root: &Path) -> io::Result<Option<Files>> {
    let Some(page) = web_source::file(&root.join("index.html"), "ui build")? else {
        return Ok(None);
    };
    let mut files = Files::from([("index.html".to_owned(), page)]);
    web_source::tree(&root.join("assets"), "assets/", &[], "ui build", &mut files)?;
    Ok(Some(files))
}

/// Keep this build as the last good one and drop the others.
fn remember(cache: &Path, hash: &str) -> io::Result<()> {
    crate::atomic::write(&cache.join(LAST), hash.as_bytes())?;
    for entry in fs::read_dir(cache)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && entry.file_name() != hash {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

/// Build in a private copy, so that no export can change the sources underneath.
fn build(cache: &Path, hash: &str, tree: &Files, npm: &Npm) -> Result<Files, String> {
    let fail = |what: &str, error: io::Error| format!("{what} ({})", error.kind());
    let scratch = tempfile::Builder::new()
        .prefix(web_release::TEMPORARY)
        .tempdir_in(cache)
        .map_err(|error| fail("no build folder", error))?;
    let work = scratch.path().join("ui");
    fs::create_dir(&work).map_err(|error| fail("no build folder", error))?;
    web_release::write(&work, tree).map_err(|error| fail("cannot copy ui", error))?;
    let own = own_folders(cache).map_err(|error| fail("no home for npm", error))?;
    let deadline = Instant::now() + npm.limit;
    for args in [["ci", "--ignore-scripts"], ["run", "build"]] {
        run(cache, &work, &args, npm, &own, deadline)?;
    }
    let mut built = Files::new();
    web_source::tree(&work.join("dist"), "", &[], "ui build", &mut built)
        .map_err(|error| fail("unusable build output", error))?;
    if let Some(reason) = web_check::refusal(&built) {
        return Err(reason);
    }
    let staged = scratch.path().join("out");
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
fn own_folders(cache: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let home = cache.with_file_name("npm-home");
    match fs::remove_dir_all(&home) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    fs::DirBuilder::new().mode(0o700).create(&home)?;
    Ok((home, cache.with_file_name("npm-cache")))
}

/// One npm step at low priority, with nothing from the service environment but PATH.
/// Its output can hold registry credentials, so it goes to a private file and into no message.
fn run(
    cache: &Path,
    work: &Path,
    args: &[&str],
    npm: &Npm,
    (home, packages): &(PathBuf, PathBuf),
    deadline: Instant,
) -> Result<(), String> {
    let step = format!("npm {}", args.join(" "));
    let mut command = Command::new("npm");
    command
        .args(args)
        .current_dir(work)
        .env_clear()
        .env("PATH", &npm.path)
        .env("HOME", home)
        .env("npm_config_cache", packages)
        // Files that are not there: no user or machine setting reaches the build. npm
        // refuses one path for both.
        .env("npm_config_userconfig", home.join("no-user-npmrc"))
        .env("npm_config_globalconfig", home.join("no-global-npmrc"))
        // Not a secret: the archive has no Git data to take the build stamp from.
        .env("PLANGRAPH_BUILD_SHA", &npm.sha)
        .stdin(Stdio::null());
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
            io::ErrorKind::NotFound => "npm is not installed or not on PATH".to_owned(),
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
