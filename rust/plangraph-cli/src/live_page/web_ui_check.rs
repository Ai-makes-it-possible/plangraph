//! `plangraph ci ui-check`: the interface's checks, with npm and the code of its packages
//! only inside the build jail. It checks the committed HEAD of the checkout it is called in.
//!
//! `install` copies HEAD into the work folder and runs `npm ci` from the lock file, `browser`
//! downloads the Chromium of the interface's own Playwright, and `test` runs the type check,
//! the unit tests, the build and the browser tests without a network. A test command counts
//! only with a report of its own that names a test which ran, of the asked slice.

use super::jail::{self, Extra, Failure, Jail};
use pg_worker_core::{git::git, priority, user_database};
use serde_json::Value;
use std::{
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

#[path = "web_ui_fit.rs"]
mod fit;
#[path = "web_ui_kept.rs"]
mod save;

const USAGE: &str = "usage: plangraph ci ui-check [install|browser|test|fit|kept] [--shard I/N]";
/// The host permits user namespaces to this path only.
const BWRAP: &str = "/usr/bin/bwrap";
const PROBE_LIMIT: Duration = Duration::from_secs(60);
/// What a browser reads besides the system: its fonts and where its libraries lie.
const BROWSER_READS: [&str; 3] = ["/etc/fonts", "/etc/ld.so.cache", "/etc/alternatives"];
/// The command line of the interface's own Playwright.
const PLAYWRIGHT: &str = "node_modules/@playwright/test/cli.js";
/// No report of the interface's tests comes near this size.
const REPORT_LIMIT: u64 = 64 << 20;

/// The test commands whose reports are read.
#[derive(Clone, Copy, PartialEq)]
enum Tests {
    Unit,
    Browser,
}

impl Tests {
    /// What the output calls them.
    fn name(self) -> &'static str {
        match self {
            Tests::Unit => "unit tests",
            Tests::Browser => "browser tests",
        }
    }

    /// Where the report of the runner counts the tests that ran; skipped ones are elsewhere.
    fn counts(self) -> &'static [&'static str] {
        match self {
            Tests::Unit => &["/numPassedTests", "/numFailedTests"],
            Tests::Browser => &["/stats/expected", "/stats/unexpected", "/stats/flaky"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Step {
    Install,
    Browser,
    Test,
    Kept,
    Fit,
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
        ["kept"] if shard.is_none() => vec![Step::Kept],
        ["fit"] if shard.is_none() => vec![Step::Fit],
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
            Step::Test => tests(&mut jail, &work, request.shard)?,
            Step::Kept => save::kept(&mut jail, &tree)?,
            Step::Fit => fit::check(&mut jail)?,
        }
    }
    Ok(())
}

/// Resolve a CI input folder before binding it into the jail.
fn proof_dir(name: &str) -> Result<PathBuf, String> {
    env::var_os(name)
        .and_then(|value| fs::canonicalize(value).ok())
        .filter(|path| path.is_dir())
        .ok_or_else(|| format!("{name} must name a readable folder"))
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
fn tests(jail: &mut Jail, work: &Path, shard: Option<(u32, u32)>) -> Result<(), String> {
    if shard.is_none_or(|(one, _)| one == 1) {
        npm(jail, false, &["run", "typecheck"])?;
        counted(jail, work, Tests::Unit, None)?;
        npm(jail, false, &["run", "build"])?;
    }
    counted(jail, work, Tests::Browser, shard)
}

/// Run one test command and demand its report of a test that ran, and of the asked slice of the
/// browser tests. The report's folder is new, so nothing but this command can have written it.
fn counted(
    jail: &mut Jail,
    work: &Path,
    tests: Tests,
    slice: Option<(u32, u32)>,
) -> Result<(), String> {
    let folder = tempfile::Builder::new()
        .prefix("report.")
        .tempdir_in(work)
        .map_err(|error| format!("no folder for a report ({})", error.kind()))?;
    let file = folder.path().join("report.json");
    let output = format!(
        "--outputFile={}",
        file.to_str().ok_or("PLANGRAPH_UI_WORK is not UTF-8")?
    );
    let mut args = match tests {
        Tests::Unit => vec![
            "test",
            "--",
            "--reporter=default",
            "--reporter=json",
            &output,
        ],
        Tests::Browser => vec!["run", "test:browser", "--", "--reporter=list,json"],
    };
    let asked = slice.map(|(one, all)| format!("--shard={one}/{all}"));
    args.extend(asked.as_deref());
    jail.extra.writable.push(folder.path().to_path_buf());
    if tests == Tests::Browser {
        let name = "PLAYWRIGHT_JSON_OUTPUT_FILE";
        jail.extra.env.push((name, file.clone().into()));
    }
    npm(jail, false, &args)?;
    jail.extra.writable.pop();
    let count = ran(&file, tests, slice).map_err(|reason| format!("{}: {reason}", tests.name()))?;
    eprintln!("ui-check: {count} {} ran", tests.name());
    Ok(())
}

/// The number of tests that ran by a report, which names the slice if one was asked. The
/// command's code wrote it, so only a plain file of a bounded size is read.
fn ran(file: &Path, tests: Tests, slice: Option<(u32, u32)>) -> Result<u64, String> {
    let unreadable = |why: &str| format!("the report cannot be read ({why})");
    let meta = fs::symlink_metadata(file).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => "no report: the command wrote none".to_owned(),
        kind => unreadable(&kind.to_string()),
    })?;
    if !meta.is_file() || meta.len() > REPORT_LIMIT {
        return Err(unreadable("not a file of a usable size"));
    }
    let text = fs::read(file).map_err(|error| unreadable(&error.kind().to_string()))?;
    let report: Value = serde_json::from_slice(&text).map_err(|_| unreadable("not JSON"))?;
    let mut count = 0u64;
    for at in tests.counts() {
        let part = report.pointer(at).and_then(Value::as_u64);
        let part = part.ok_or_else(|| unreadable(&format!("no number at {at}")))?;
        count = count.saturating_add(part);
    }
    if let Some((one, all)) = slice {
        let named = &report["config"]["shard"];
        if named["current"] != one || named["total"] != all {
            return Err(format!("the report is not of slice {one}/{all}"));
        }
    }
    if count == 0 {
        return Err("no test ran".into());
    }
    Ok(count)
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
