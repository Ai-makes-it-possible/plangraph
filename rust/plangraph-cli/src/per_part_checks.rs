//! The landing train's per-part checks that a writer's fast checks run too.

use pg_worker_core::test_postgres::{self, Fixture};
use postgres::{Config, NoTls};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The step that rebuilds the committed examples, which needs Python and a PostgreSQL of its own.
pub(crate) const EXAMPLES: &str = "rendered-examples";

const LIST: &str = include_str!("per_part_checks.toml");

#[derive(Deserialize)]
struct List {
    windows: CrossCheck,
    examples: Examples,
}

#[derive(Deserialize)]
pub(crate) struct CrossCheck {
    pub(crate) target: String,
    pub(crate) packages: Vec<String>,
}

#[derive(Deserialize)]
struct Examples {
    script: String,
}

impl CrossCheck {
    /// The Cargo arguments that check libraries, binaries and test targets of `packages`.
    pub(crate) fn args<'a>(&'a self, packages: impl Iterator<Item = &'a String>) -> Vec<&'a str> {
        let mut args = vec!["check", "--target", &self.target, "--all-targets"];
        args.extend(packages.flat_map(|package| ["-p", package]));
        args
    }
}

fn list() -> Result<List, String> {
    toml::from_str(LIST).map_err(|error| format!("per_part_checks.toml: {error}"))
}

pub(crate) fn windows() -> Result<CrossCheck, String> {
    list().map(|list| list.windows)
}

/// The checks one change owes: labelled argv, and a line for each check this host cannot run.
pub(crate) struct Owed {
    pub(crate) steps: Vec<(String, Vec<String>)>,
    pub(crate) not_run: Vec<String>,
}

fn installed(root: &Path, target: &str) -> bool {
    let mut rustup = Command::new("rustup");
    // A service or non-login shell leaves the rustup directory off PATH.
    if let Some(path) = pg_worker_core::cargo_bin::child_path() {
        rustup.env("PATH", path);
    }
    rustup
        .args(["target", "list", "--installed"])
        .current_dir(root)
        .output()
        .is_ok_and(|out| {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .any(|line| line.trim() == target)
        })
}

fn server_tools() -> Option<PathBuf> {
    // The private cluster listens on a Unix socket only.
    cfg!(unix)
        .then(|| test_postgres::tools(&std::env::var_os("PATH").unwrap_or_default()))
        .flatten()
}

/// What this host lacks for the examples check.
fn examples_gap(database: bool, python: impl FnOnce() -> Option<PathBuf>) -> Option<&'static str> {
    if !database {
        return Some("no PLANGRAPH_TEST_PG_DSN and no PostgreSQL server tools");
    }
    let probe = format!("{}; import yaml", test_postgres::PSYCOPG_PROBE);
    let imports = python().is_some_and(|python| {
        Command::new(python)
            .args(["-c", &probe])
            .output()
            .is_ok_and(|out| out.status.success())
    });
    (!imports).then_some("no Python with pytest, psycopg and yaml")
}

/// The database of one examples check: the test server that was opted into, or a private cluster.
/// Never the `PG_DSN` of the caller, which may name a live keeper.
pub(crate) struct Database {
    given: Option<String>,
    schema: String,
    _cluster: Option<Fixture>,
}

impl Database {
    /// Point `command` at it. `None` leaves the command without a database, so the check is red.
    pub(crate) fn open(command: &mut Command) -> Option<Self> {
        test_postgres::sanitize(command);
        let given = test_postgres::authorized_dsn();
        let cluster = match server_tools().filter(|_| given.is_none()) {
            Some(tools) => {
                let deadline = Instant::now() + Duration::from_secs(120);
                Fixture::start(&tools, deadline, |tool| Command::new(tool))
                    .map_err(|error| eprintln!("{EXAMPLES}: no private PostgreSQL: {error}"))
                    .ok()
            }
            None => None,
        };
        let dsn = given
            .clone()
            .or_else(|| cluster.as_ref().map(|cluster| cluster.dsn().to_owned()))?;
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let schema = format!("examples_{}_{}", std::process::id(), since.as_nanos());
        command.env("PG_DSN", dsn).env("PG_SCHEMA", &schema);
        Some(Self {
            given,
            schema,
            _cluster: cluster,
        })
    }
}

impl Drop for Database {
    /// A private cluster goes with its directory; a given server keeps no schema of this run.
    fn drop(&mut self) {
        let Some(dsn) = &self.given else { return };
        let dropped = dsn.parse::<Config>().and_then(|mut config| {
            config
                .connect_timeout(Duration::from_secs(10))
                .connect(NoTls)?
                .batch_execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema))
        });
        if let Err(error) = dropped {
            eprintln!("{EXAMPLES}: schema {} is left behind: {error}", self.schema);
        }
    }
}

/// `lint` names the workspace crates whose sources changed, `selected` those and their dependents.
pub(crate) fn owed(
    root: &Path,
    paths: &[String],
    lint: &[String],
    selected: &[String],
    python: impl FnOnce() -> Option<PathBuf>,
) -> Result<Owed, String> {
    let List { windows, examples } = list()?;
    let mut owed = Owed {
        steps: Vec::new(),
        not_run: Vec::new(),
    };
    let strings = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    if paths
        .iter()
        .any(|path| crate::ci_select::example_input(path))
        && root.join(&examples.script).is_file()
    {
        let database = test_postgres::authorized_dsn().is_some() || server_tools().is_some();
        match examples_gap(database, python) {
            Some(gap) => owed
                .not_run
                .push(format!("not run on this host: {EXAMPLES} ({gap})")),
            None => owed.steps.push((
                EXAMPLES.into(),
                strings(&["python3", &examples.script, "--check"]),
            )),
        }
    }
    let cargo = |args: &[&str]| {
        let mut argv = strings(&["cargo"]);
        argv.extend(strings(&args[..1]));
        argv.extend(strings(&["--manifest-path", "rust/Cargo.toml"]));
        argv.extend(strings(&args[1..]));
        argv
    };
    if !lint.is_empty() {
        // Without the test targets, so a module that only a test feature compiles is missed.
        let mut args = vec!["check"];
        args.extend(lint.iter().flat_map(|package| ["-p", package]));
        owed.steps
            .push(("rust/check-without-test-features".into(), cargo(&args)));
    }
    let crossed: Vec<_> = windows
        .packages
        .iter()
        .filter(|package| selected.contains(package))
        .collect();
    if !crossed.is_empty() {
        if installed(root, &windows.target) {
            let args = windows.args(crossed.into_iter());
            owed.steps.push(("windows-cross".into(), cargo(&args)));
        } else {
            owed.not_run.push(format!(
                "not run on this host: windows-cross (target {} is not installed)",
                windows.target
            ));
        }
    }
    Ok(owed)
}

#[cfg(test)]
mod tests {
    use super::examples_gap;

    #[test]
    fn the_examples_check_names_the_database_or_python_it_lacks() {
        let none = || None;
        assert_eq!(
            examples_gap(false, none),
            Some("no PLANGRAPH_TEST_PG_DSN and no PostgreSQL server tools")
        );
        assert_eq!(
            examples_gap(true, none),
            Some("no Python with pytest, psycopg and yaml")
        );
    }
}
