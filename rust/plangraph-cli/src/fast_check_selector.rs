//! Project the checkout selector and its CI jobs into local steps.
use super::{
    gate::{diff_step, SELECTOR},
    output, step, Result, Step,
};
use crate::fast_check_packages::{packages, Package};
use std::collections::BTreeSet;
use std::path::Path;

#[path = "fast_check_affected.rs"]
mod affected_rust;

const GUARD_TEST: &str = "tests/test_spawner_import_guard.py";
const SPAWNER_HELPER: &str = "fleet-spawnd";
const SPAWNER_TEST_INPUTS: &[&str] = &[
    "tests/test_fleet_snapshot.py",
    "tests/test_merge_batch_build.py",
];

/// Build the checkout's executable for tests that launch a spawner fixture.
fn spawner_helper() -> Step {
    step(
        SPAWNER_HELPER,
        &[
            "cargo",
            "build",
            "--locked",
            "--manifest-path",
            "rust/Cargo.toml",
            "-p",
            "pg-spawnd",
            "--bin",
            "pg-spawnd",
        ],
    )
}

/// fmt and clippy over `lint`, then the tests of `test`, in the workspace of `manifest`; the
/// worker's tests run under the Temporal wrapper. A verb with no package is left out.
fn cargo_steps(label: &str, manifest: &str, lint: &[String], test: &[String]) -> Vec<Step> {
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
pub(super) fn test_command(manifest: &str, args: Vec<String>) -> Vec<String> {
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
fn affected_cargo_steps(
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
            if cfg!(unix)
                && package.name == "plangraph-cli"
                && selection.integration.contains("keeper_events")
            {
                steps.push(spawner_helper());
            }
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
pub(super) fn print_rust_test_plan(root: &Path, paths: &[String]) -> Result<()> {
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

/// Cargo test programs a unit-test step of the crate in `dir` starts: its library and each binary.
pub(crate) fn unit_programs(dir: &Path) -> usize {
    let src = dir.join("src");
    let bins = std::fs::read_dir(src.join("bin")).map_or(0, |entries| {
        entries
            .flatten()
            .filter(|entry| {
                let path = entry.path();
                path.extension().is_some_and(|ext| ext == "rs") || path.join("main.rs").is_file()
            })
            .count()
    });
    usize::from(src.join("lib.rs").is_file()) + usize::from(src.join("main.rs").is_file()) + bins
}

/// Test programs the affected plan for `paths` starts: one per named integration target and, for a
/// package with unit tests, its library and binaries. The count reads manifests and sources as data and
/// never runs a script of the checkout, so the trusted selector may call it on a pull request; it leaves
/// out the tests that only a reference lookup (`tools/preflight.py`) would add. An unreadable plan is an error.
pub(crate) fn rust_test_programs(root: &Path, paths: &[String]) -> Result<usize> {
    let mut programs = 0;
    for package in packages(root, paths, true, false)? {
        let owner = package.manifest.trim_end_matches("/Cargo.toml");
        let selection = affected_rust::targets(root, owner, paths.iter());
        programs += selection.integration.len();
        if !selection.unit.is_empty() {
            programs += unit_programs(&root.join(owner)).max(1);
        }
    }
    Ok(programs)
}

/// Project checkout selection into repository lint and test steps.
pub(super) fn plan(
    root: &Path,
    base: &str,
    paths: &[String],
    train: bool,
) -> Result<(String, Vec<Step>)> {
    let rust_policy = root
        .join(pg_worker_core::check_role::CI_POLICY_SOURCE)
        .is_file();
    let select = |paths: &[String], full: bool, affected: bool| {
        if rust_policy {
            return Ok(crate::ci_select::local_selection(paths, full, affected));
        }
        let mut argv = vec!["python3".into(), SELECTOR.into(), "select".into()];
        if full {
            argv.push("--full".into());
        } else if affected {
            argv.push("--affected".into());
        }
        argv.push("--files".into());
        argv.extend_from_slice(paths);
        output(root, &argv)
    };
    let raw = select(paths, false, false)?;
    let requested_full = raw.lines().any(|line| line == "full=true");
    let selection = if train || requested_full {
        select(paths, train, !train)?
    } else {
        raw
    };
    let enabled = |job: &str| {
        selection
            .lines()
            .any(|line| line.trim() == format!("{job}=true"))
    };
    let mut steps = vec![
        step(
            "scrub",
            &[
                "python3",
                "tools/split/scrub_check.py",
                "--base",
                base,
                "--head",
                "HEAD",
                ".",
                "--rules",
                "tools/split/manifest.toml",
                "--rules",
                "tools/split/scrub_ci.toml",
            ],
        ),
        step("file-size", &["python3", "tools/check_file_size.py"]),
        step(
            "new-code-lang",
            &[
                "cargo",
                "run",
                "--quiet",
                "--locked",
                "--manifest-path",
                "rust/Cargo.toml",
                "-p",
                "pg-policy",
                "--",
                "--fast-check",
                "--base",
                base,
            ],
        ),
        step(
            "changelog-docs",
            &[
                "python3",
                "tools/check_changelog_docs.py",
                "--base",
                base,
                "--head",
                "HEAD",
            ],
        ),
        step(
            "commit-gate",
            &[
                "python3",
                "tools/ci_commit_gate.py",
                "check",
                "--base",
                base,
                "--head",
                "HEAD",
            ],
        ),
        diff_step(base),
    ];
    let python = enabled("pytest") || enabled("pytest-postgres") || enabled("browser");
    let affected = python.then(|| {
        let mut affected = step(
            "affected-tests",
            &[
                "python3",
                "tools/affected_tests.py",
                "--base",
                base,
                "--local",
                "--files-only",
                "--keep-local-bound",
                "--run",
                "--require-tests",
                "--skip-postgres",
            ],
        );
        for path in paths {
            affected.args.extend(["--changed".into(), path.clone()]);
        }
        affected
    });
    let rust = ["rust", "rust-worker", "rust-spike"]
        .iter()
        .any(|job| enabled(job));
    let references = if !train && (rust || python) {
        affected_rust::references(root, paths)?
    } else {
        BTreeSet::new()
    };
    let rust = rust || !references.is_empty();
    // The selection decides both the guard run and the pg-spawnd prebuild.
    let affected_tests: Vec<String> = match &affected {
        Some(affected)
            if rust
                || SPAWNER_TEST_INPUTS
                    .iter()
                    .any(|path| root.join(path).is_file()) =>
        {
            let mut select = affected.args.clone();
            select.retain(|arg| arg != "--run");
            let selected = output(root, &select)?;
            let plan: serde_json::Value = serde_json::from_str(
                selected
                    .lines()
                    .next()
                    .ok_or("missing affected test plan")?,
            )
            .map_err(|error| error.to_string())?;
            plan["tests"]
                .as_array()
                .ok_or("invalid affected test plan")?
                .iter()
                .filter_map(|path| path.as_str().map(String::from))
                .collect()
        }
        _ => Vec::new(),
    };
    if rust {
        // Run the guard once, through the affected tests when they select it.
        if !affected_tests.iter().any(|t| t == GUARD_TEST) {
            steps.insert(
                0,
                step(
                    "rust-test-env",
                    &["python3", "-m", "pytest", "-q", GUARD_TEST],
                ),
            );
        }
        let external_paths: Vec<_> = paths
            .iter()
            .filter(|path| !path.starts_with("rust/"))
            .cloned()
            .collect();
        let external_rust = !external_paths.is_empty()
            && select(&external_paths, false, false)?
                .lines()
                .any(|line| line.trim() == "rust=true");
        let full = enabled("full");
        let mut selected = packages(
            root,
            paths,
            full || external_rust || !train,
            full || requested_full,
        )?;
        if enabled("rust-worker") && !selected.iter().any(|p| p.name == "pg-worker") {
            selected.push(Package {
                manifest: "rust/worker/Cargo.toml".into(),
                name: "pg-worker".into(),
                lint: false,
                standalone: true,
            });
        }
        if train {
            selected.retain(|p| {
                !(p.manifest.starts_with("rust/worker/") && !enabled("rust-worker")
                    || p.manifest.starts_with("rust/spikes/") && !enabled("rust-spike"))
            });
        }
        let bounded_tests =
            (!train).then(|| affected_cargo_steps(root, paths, &references, &selected));
        let (main, own): (Vec<Package>, Vec<Package>) =
            selected.into_iter().partition(|p| !p.standalone);
        if main.iter().any(|p| p.lint)
            || bounded_tests
                .as_ref()
                .is_some_and(|steps| !steps.is_empty())
            || full
        {
            steps.push(step(
                "jail-helper",
                &[
                    "cargo",
                    "build",
                    "--manifest-path",
                    "rust/Cargo.toml",
                    "-p",
                    "pg-jail",
                ],
            ));
        }
        // One cargo call per verb for the whole workspace, as CI runs it: cargo then builds
        // the selected packages in parallel instead of one package after another.
        let names = |lint: bool, set: &[Package]| -> Vec<String> {
            set.iter()
                .filter(|p| p.lint || !lint)
                .map(|p| p.name.clone())
                .collect()
        };
        steps.extend(cargo_steps(
            "rust",
            "rust/Cargo.toml",
            &names(true, &main),
            &if train { names(false, &main) } else { vec![] },
        ));
        for package in own {
            let lint = if package.lint {
                vec![package.name.clone()]
            } else {
                vec![]
            };
            steps.extend(cargo_steps(
                &package.name,
                &package.manifest,
                &lint,
                if train {
                    std::slice::from_ref(&package.name)
                } else {
                    &[]
                },
            ));
        }
        steps.extend(bounded_tests.into_iter().flatten());
    }
    if train && enabled("full") || !affected_tests.is_empty() {
        steps.extend(pytest_policy_step(root));
    }
    if train && enabled("full") {
        steps.push(step(
            "affected-tests",
            &["python3", "tools/affected_tests.py", "--full", "--run"],
        ));
    } else if let Some(mut affected) = affected {
        if affected_tests
            .iter()
            .any(|path| SPAWNER_TEST_INPUTS.contains(&path.as_str()))
        {
            if !steps.iter().any(|step| step.label == SPAWNER_HELPER) {
                steps.push(spawner_helper());
            }
            affected.args.push("--fleet-spawnd-prebuilt".into());
        }
        steps.push(affected);
    }
    steps.sort_by_key(Step::is_test);
    Ok((selection, steps))
}

pub(super) const PYTEST_POLICY_CLI: &str = "pytest-policy-cli";

/// Build the checkout's Keeper policy executable for pytest when its source is present.
pub(super) fn pytest_policy_step(root: &Path) -> Option<Step> {
    root.join("rust/plangraph-cli/src/keeper_policy.rs")
        .is_file()
        .then(|| {
            step(
                PYTEST_POLICY_CLI,
                &[
                    "cargo",
                    "build",
                    "--locked",
                    "--manifest-path",
                    "rust/Cargo.toml",
                    "-p",
                    "plangraph-cli",
                    "--bin",
                    "plangraph",
                ],
            )
        })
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
