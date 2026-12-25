//! The Cargo steps of the fast-check plan: lint and test argv for the affected packages.
use super::{affected_rust, Result, Step};
use crate::fast_check_packages::{packages, Package};
use std::collections::BTreeSet;
use std::path::Path;

/// fmt and clippy over `lint`, then the tests of `test`, in the workspace of `manifest`; the
/// worker's tests run under the Temporal wrapper. A verb with no package is left out.
pub(super) fn cargo_steps(
    label: &str,
    manifest: &str,
    lint: &[String],
    test: &[String],
) -> Vec<Step> {
    let mut steps = Vec::new();
    for (verb, names, tail) in [
        ("fmt", lint, &["--", "--check"][..]),
        (
            "clippy",
            lint,
            &["--all-targets", "--", "-D", "warnings"][..],
        ),
        ("test", test, &["--no-fail-fast"][..]),
    ] {
        if names.is_empty() {
            continue;
        }
        let mut args: Vec<String> = ["cargo", verb, "--manifest-path", manifest]
            .map(String::from)
            .into();
        args.extend(names.iter().flat_map(|n| ["-p".to_string(), n.clone()]));
        args.extend(tail.iter().map(|s| (*s).to_string()));
        if verb == "test" {
            args = test_command(manifest, args);
        }
        steps.push(Step {
            label: format!("{label}/{verb}"),
            args,
        });
    }
    steps
}

/// Wrap worker tests using the same Temporal fixture as the full run.
pub(crate) fn test_command(manifest: &str, args: Vec<String>) -> Vec<String> {
    if !manifest.starts_with("rust/worker/") {
        return args;
    }
    [
        "cargo",
        "run",
        "--manifest-path",
        "rust/Cargo.toml",
        "-p",
        "pg-spawnd",
        "--bin",
        "ci-temporal",
        "--",
    ]
    .map(String::from)
    .into_iter()
    .chain(args)
    .collect()
}

/// Run only named targets or filtered unit tests for every affected package.
pub(super) fn affected_cargo_steps(
    root: &Path,
    paths: &[String],
    references: &BTreeSet<String>,
    packages: &[Package],
) -> Vec<Step> {
    let mut steps = Vec::new();
    for package in packages {
        let owner = package.manifest.trim_end_matches("/Cargo.toml");
        let manifest = if package.standalone {
            package.manifest.as_str()
        } else {
            "rust/Cargo.toml"
        };
        let selection = affected_rust::targets(root, owner, paths.iter().chain(references));
        let mut cargo = [
            "cargo",
            "test",
            "--manifest-path",
            manifest,
            "-p",
            &package.name,
            "--no-fail-fast",
        ]
        .map(String::from)
        .to_vec();
        if !selection.integration.is_empty() {
            let mut integration = cargo.clone();
            integration.extend(
                selection
                    .integration
                    .iter()
                    .flat_map(|name| ["--test".into(), name.clone()]),
            );
            steps.push(Step {
                label: format!("{}/integration/test", package.name),
                args: test_command(&package.manifest, integration),
            });
        }
        if !selection.unit.is_empty() {
            if root.join(owner).join("src/lib.rs").is_file() {
                cargo.push("--lib".into());
            }
            cargo.extend(["--bins".into(), "--".into()]);
            cargo.extend(selection.unit);
            steps.push(Step {
                label: format!("{}/unit/test", package.name),
                args: test_command(&package.manifest, cargo),
            });
        }
    }
    steps
}

/// fmt and clippy, test targets included, over the changed crates and their dependents.
pub(crate) fn lint_commands(root: &Path, paths: &[String]) -> Result<Vec<Vec<String>>> {
    // A shared CI input lints every crate, as the fast-check plan does.
    let shared = !paths.is_empty()
        && crate::ci_select::local_selection(paths, false, false)
            .lines()
            .any(|line| line == "full=true");
    let rust: Vec<String> = paths
        .iter()
        .filter(|path| path.starts_with("rust/") || *path == "rust-toolchain.toml")
        .cloned()
        .collect();
    if rust.is_empty() && !shared {
        return Ok(Vec::new());
    }
    let mut selected = packages(root, &rust, shared, shared)?;
    if selected.is_empty() {
        // A path no crate owns lints every crate, as the push preflight does.
        selected = packages(root, &rust, true, true)?;
    }
    let (standalone, members): (Vec<_>, Vec<_>) =
        selected.into_iter().partition(|package| package.standalone);
    let names: Vec<_> = members.into_iter().map(|package| package.name).collect();
    let mut steps = cargo_steps("rust", "rust/Cargo.toml", &names, &[]);
    for package in standalone {
        let names = std::slice::from_ref(&package.name);
        steps.extend(cargo_steps(&package.name, &package.manifest, names, &[]));
    }
    Ok(steps.into_iter().map(|step| step.args).collect())
}

/// Print affected Cargo argv for hosted CI, which owns its execution environment.
pub(crate) fn print_rust_test_plan(root: &Path, paths: &[String]) -> Result<()> {
    let packages = packages(root, paths, true, false)?;
    let references = affected_rust::references(root, paths)?;
    let steps = affected_cargo_steps(root, paths, &references, &packages);
    let commands = steps.into_iter().map(|step| step.args).collect::<Vec<_>>();
    println!(
        "{}",
        serde_json::to_string(&commands).map_err(|e| e.to_string())?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The workspace manifest and the package's fixture wrapper are independent choices.
    #[test]
    fn review_regression_affected_worker_package_uses_temporal() {
        let root = tempfile::tempdir().unwrap();
        let package = Package {
            name: "fixture-worker".into(),
            manifest: "rust/worker/fixture/Cargo.toml".into(),
            lint: true,
            standalone: false,
        };
        let path = "rust/worker/fixture/tests/example.rs";
        let fixture = root.path().join(path);
        std::fs::create_dir_all(fixture.parent().unwrap()).unwrap();
        std::fs::write(fixture, "#[test]\nfn fixture() {}\n").unwrap();
        let steps = affected_cargo_steps(root.path(), &[path.into()], &BTreeSet::new(), &[package]);
        let [step] = steps.as_slice() else {
            panic!("expected one integration target");
        };
        assert!(step.args.iter().any(|arg| arg == "ci-temporal"));
        assert!(step
            .args
            .windows(4)
            .any(|args| args == ["--manifest-path", "rust/Cargo.toml", "-p", "fixture-worker"]));
    }
}
