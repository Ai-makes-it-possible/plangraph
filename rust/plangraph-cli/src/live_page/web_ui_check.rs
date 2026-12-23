//! `plangraph ci ui-check`: the interface's checks, with npm and the code of its packages
//! only inside the build jail. It checks the committed HEAD of the checkout it is called in.
//!
//! `install` copies HEAD into the work folder and runs `npm ci` from the lock file, `browser`
//! downloads the Chromium of the interface's own Playwright, and `test` runs the type check,
//! the unit tests, the build and the browser tests without a network.

use super::jail::{self, Extra, Failure, Jail};
use pg_worker_core::{git::git, priority, user_database};
use std::{
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

const USAGE: &str = "usage: plangraph ci ui-check [install|browser|test] [--shard I/N]";
/// The host permits user namespaces to this path only.
const BWRAP: &str = "/usr/bin/bwrap";
const PROBE_LIMIT: Duration = Duration::from_secs(60);
/// What a browser reads besides the system: its fonts and where its libraries lie.
const BROWSER_READS: [&str; 3] = ["/etc/fonts", "/etc/ld.so.cache", "/etc/alternatives"];
/// The command line of the interface's own Playwright.
const PLAYWRIGHT: &str = "node_modules/@playwright/test/cli.js";

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Step {
    Install,
    Browser,
    Test,
}

/// Which steps to run, and which slice of the browser tests.
#[derive(Debug, PartialEq)]
pub(super) struct Request {
    pub steps: Vec<Step>,
    pub shard: Option<(u32, u32)>,
}

/// Where the checks run.
pub(super) struct Place {
    /// The checkout whose HEAD is checked.
    pub repo: PathBuf,
    /// Holds the copy of HEAD, npm's home and its package cache.
    pub work: PathBuf,
    /// Where the downloaded browser lies.
    pub browsers: PathBuf,
    pub path: OsString,
    pub bwrap: PathBuf,
    /// Folders no node installation may hold, so that the jail never gets them.
    pub private: Vec<PathBuf>,
}

/// The entry of `plangraph ci ui-check`.
pub(crate) fn run(args: &[String]) -> i32 {
    let outcome = request(args).and_then(|request| {
        let (place, _scratch) = place(&request)?;
        check(&request, &place)
    });
    match outcome {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("ui-check: {reason}");
            1
        }
    }
}

/// Read the step, all of them when none is named, and the slice.
pub(super) fn request(args: &[String]) -> Result<Request, String> {
    let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut shard = None;
    if let Some(at) = args.iter().position(|arg| *arg == "--shard") {
        let slice = args.get(at + 1).and_then(|text| text.split_once('/'));
        let slice = slice.and_then(|(one, all)| Some((one.parse().ok()?, all.parse().ok()?)));
        shard = Some(
            slice
                .filter(|&(one, all)| one >= 1 && one <= all)
                .ok_or(USAGE)?,
        );
        args.drain(at..at + 2);
    }
    let steps = match args[..] {
        [] => vec![Step::Install, Step::Browser, Step::Test],
        ["install"] => vec![Step::Install],
        ["browser"] => vec![Step::Browser],
        ["test"] => vec![Step::Test],
        _ => return Err(USAGE.into()),
    };
    Ok(Request { steps, shard })
}

/// The folders from the environment; a run of all steps may use a folder of its own.
fn place(request: &Request) -> Result<(Place, Option<tempfile::TempDir>), String> {
    let set = |name| env::var_os(name).filter(|value| !value.is_empty());
    let (work, scratch) = match set("PLANGRAPH_UI_WORK") {
        Some(folder) => (PathBuf::from(folder), None),
        None if request.steps.len() > 1 => {
            let folder = tempfile::Builder::new()
                .prefix("ui-check.")
                .tempdir()
                .map_err(|error| format!("no work folder ({})", error.kind()))?;
            (folder.path().to_path_buf(), Some(folder))
        }
        None => return Err("one step alone needs PLANGRAPH_UI_WORK".into()),
    };
    let home = PathBuf::from(set("HOME").ok_or("HOME is not set")?);
    let browsers = set("PLANGRAPH_UI_BROWSERS")
        .map_or_else(|| home.join(".cache/plangraph/ui-browsers"), PathBuf::from);
    let mut private = vec![home];
    private.extend(user_database::account_home().ok());
    let repo = git(Path::new("."), &["rev-parse", "--show-toplevel"])
        .map_err(|error| error.to_string())?;
    let place = Place {
        repo: repo.into(),
        work,
        browsers,
        path: set("PATH").ok_or("PATH is not set")?,
        bwrap: BWRAP.into(),
        private,
    };
    Ok((place, scratch))
}

/// A folder of this name, under the real path the jail binds it at.
fn made(path: PathBuf) -> Result<PathBuf, String> {
    fs::create_dir_all(&path)
        .and_then(|()| fs::canonicalize(&path))
        .map_err(|error| format!("cannot make {} ({})", path.display(), error.kind()))
}

/// Replace `tree` with the committed HEAD of the checkout, without its settings or remotes.
fn copy_head(repo: &Path, tree: &Path) -> Result<(), String> {
    match fs::remove_dir_all(tree) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(format!("cannot remove the last copy ({})", error.kind()))
        }
        _ => {}
    }
    let tree = made(tree.to_path_buf())?;
    let from = format!("file://{}", repo.display());
    for args in [
        &["init", "--quiet"][..],
        &["fetch", "--quiet", "--depth", "1", &from, "HEAD"],
        &["checkout", "--quiet", "--detach", "FETCH_HEAD"],
    ] {
        git(&tree, args).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Run the asked steps. Without a working jail nothing of the interface is run.
pub(super) fn check(request: &Request, place: &Place) -> Result<(), String> {
    let work = made(place.work.clone())?;
    let private: Vec<&Path> = place
        .private
        .iter()
        .chain([&work])
        .map(PathBuf::as_path)
        .collect();
    let tool = jail::find(&place.path, &private).map_err(reason)?;
    let tree = work.join("tree");
    if request.steps.contains(&Step::Install) {
        copy_head(&place.repo, &tree)?;
    }
    if !tree.join("ui/package-lock.json").is_file() {
        return Err("no copy of the interface here: run the install step first".into());
    }
    let browsers = made(place.browsers.clone())?;
    let sha = git(&tree, &["rev-parse", "--short", "HEAD"]).map_err(|error| error.to_string())?;
    let mut jail = Jail {
        bwrap: &place.bwrap,
        tool: &tool,
        work: tree.join("ui"),
        home: made(work.join("home"))?,
        packages: made(work.join("packages"))?,
        path: &place.path,
        sha: &sha,
        extra: Extra::default(),
    };
    jail.probe(PROBE_LIMIT).map_err(reason)?;
    for &step in &request.steps {
        jail.extra = extra(step, &tree, &browsers);
        match step {
            Step::Install => npm(&jail, true, &["ci", "--ignore-scripts"])?,
            Step::Browser => {
                let node = Path::new("node");
                in_jail(&jail, true, node, &[PLAYWRIGHT, "install", "chromium"])?;
            }
            Step::Test => tests(&jail, request.shard)?,
        }
    }
    Ok(())
}

/// The sentence of a jail that cannot be made.
fn reason(failure: Failure) -> String {
    let (Failure::Build(reason) | Failure::Host(reason)) = failure;
    reason
}

/// The checkout around the interface is read by its tests; only the download writes a browser.
fn extra(step: Step, tree: &Path, browsers: &Path) -> Extra {
    let mut extra = Extra {
        readable: vec![tree.to_path_buf()],
        writable: Vec::new(),
        env: vec![
            ("PLAYWRIGHT_BROWSERS_PATH", browsers.into()),
            ("LANG", "C.UTF-8".into()),
        ],
    };
    extra.readable.extend(BROWSER_READS.map(PathBuf::from));
    match step {
        Step::Browser => extra.writable.push(browsers.to_path_buf()),
        _ => extra.readable.push(browsers.to_path_buf()),
    }
    extra
}

/// Everything `npm run check` runs; the slices after the first run browser tests only.
fn tests(jail: &Jail, shard: Option<(u32, u32)>) -> Result<(), String> {
    if shard.is_none_or(|(one, _)| one == 1) {
        for args in [&["run", "typecheck"][..], &["test"], &["run", "build"]] {
            npm(jail, false, args)?;
        }
    }
    let slice = shard.map(|(one, all)| format!("--shard={one}/{all}"));
    let mut args = vec!["run", "test:browser"];
    if let Some(slice) = &slice {
        args.extend(["--", slice]);
    }
    npm(jail, false, &args)
}

/// One npm command in the jail.
fn npm(jail: &Jail, network: bool, args: &[&str]) -> Result<(), String> {
    in_jail(jail, network, &jail.tool.program, args)
}

/// Run one command in the jail at build priority, its output going to the caller's.
fn in_jail(jail: &Jail, network: bool, program: &Path, args: &[&str]) -> Result<(), String> {
    let name = program.file_stem().unwrap_or_default().to_string_lossy();
    let name = name.strip_suffix("-cli").unwrap_or(&name);
    let what = format!("{name} {}", args.join(" "));
    let net = if network { "" } else { ", no network" };
    eprintln!("ui-check: {what} (in the jail{net})");
    let mut command = jail.command(network, program, args);
    priority::apply(&mut command, priority::Class::BUILD);
    let status = command
        .status()
        .map_err(|error| format!("{what} could not run ({})", error.kind()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{what} failed ({status})"))
    }
}

#[cfg(test)]
#[path = "web_ui_check_tests.rs"]
mod tests;
