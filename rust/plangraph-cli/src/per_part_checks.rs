//! The landing train's per-part checks that a writer's fast checks run too.

#[cfg(unix)]
use pg_worker_core::test_postgres;
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    process::Command,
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

/// The checks one change owes: labelled argv, and a line for each check this host cannot run.
pub(crate) struct Owed {
    pub(crate) steps: Vec<(String, Vec<String>)>,
    pub(crate) not_run: Vec<Pending>,
}

/// One applicable check whose prerequisites are unavailable.
pub(crate) struct Pending {
    pub(crate) label: &'static str,
    pub(crate) reason: String,
}

impl Pending {
    /// Print the missing prerequisite and return the receipt's pending check row.
    pub(crate) fn report(self) -> pg_worker_core::fast_check_stamp::Check {
        println!("not run on this host: {} ({})", self.label, self.reason);
        pg_worker_core::fast_check_stamp::Check {
            label: self.label.into(),
            rc: pg_worker_core::fast_check_stamp::PENDING_CHECK,
            seconds: 0.0,
        }
    }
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

/// Discover the test database facilities without consulting the caller's Keeper DSN.
fn database_gap() -> Option<&'static str> {
    #[cfg(unix)]
    {
        if test_postgres::authorized_dsn().is_some() {
            return (!database::psql_available())
                .then_some("no psql for the authorized test database");
        }
        (database::server_tools().is_none())
            .then_some("no PLANGRAPH_TEST_PG_DSN and no PostgreSQL server tools")
    }
    #[cfg(not(unix))]
    {
        Some("the rendered-examples database fixture requires Unix")
    }
}

#[cfg(unix)]
#[path = "per_part_database.rs"]
mod database;
#[cfg(unix)]
pub(crate) use database::Database;

/// An applicable check never reaches execution on a platform without its database fixture.
#[cfg(not(unix))]
pub(crate) struct Database;
#[cfg(not(unix))]
impl Database {
    /// Refuse opening a test fixture on an unsupported platform.
    pub(crate) fn open(_: &mut Command) -> Result<Self, &'static str> {
        Err("the rendered-examples database fixture requires Unix")
    }

    /// The unsupported platform never owns a schema.
    pub(crate) fn cleanup(self) -> Result<(), String> {
        Ok(())
    }
}

/// The generator and the interpreter that satisfied its import probe.
pub(crate) struct ExampleCheck {
    pub(crate) script: String,
    pub(crate) python: PathBuf,
}

/// Plan the applicable generator check before the checkout's other Python steps.
pub(crate) fn examples(
    root: &Path,
    paths: &[String],
    python: impl FnOnce() -> Option<PathBuf>,
) -> Result<Option<Result<ExampleCheck, Pending>>, String> {
    if !paths
        .iter()
        .any(|path| crate::ci_select::example_input(path))
    {
        return Ok(None);
    }
    let script = list()?.examples.script;
    let result = (|| {
        if !root.join(&script).is_file() {
            return Err("the rendered-examples script is missing");
        }
        if let Some(gap) = database_gap() {
            return Err(gap);
        }
        let python = python().ok_or("no Python with psycopg and yaml")?;
        Ok(ExampleCheck { script, python })
    })();
    Ok(Some(result.map_err(|reason| Pending {
        label: EXAMPLES,
        reason: reason.into(),
    })))
}

/// `lint` names the workspace crates whose sources changed, `selected` those and their dependents.
pub(crate) fn owed(
    root: &Path,
    lint: &[String],
    selected: &[String],
    joined_windows: bool,
) -> Result<Owed, String> {
    let windows = list()?.windows;
    let mut owed = Owed {
        steps: Vec::new(),
        not_run: Vec::new(),
    };
    let strings = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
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
        .filter(|package| joined_windows || selected.contains(package))
        .collect();
    if !crossed.is_empty() {
        if installed(root, &windows.target) {
            let args = windows.args(crossed.into_iter());
            owed.steps.push(("windows-cross".into(), cargo(&args)));
        } else {
            owed.not_run.push(Pending {
                label: "windows-cross",
                reason: format!("target {} is not installed", windows.target),
            });
        }
    }
    Ok(owed)
}
