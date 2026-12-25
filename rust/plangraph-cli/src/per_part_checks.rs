//! The landing train's per-part checks that a writer's fast checks run too.

use serde::Deserialize;
use std::path::Path;
use std::process::Command;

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
    Command::new("rustup")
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

/// `lint` names the workspace crates whose sources changed, `selected` those and their dependents.
pub(crate) fn owed(
    root: &Path,
    paths: &[String],
    lint: &[String],
    selected: &[String],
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
        owed.steps.push((
            "rendered-examples".into(),
            strings(&["python3", &examples.script, "--check"]),
        ));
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
