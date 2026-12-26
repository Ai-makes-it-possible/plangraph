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
#[path = "fast_check_cargo.rs"]
mod cargo_plan;
use cargo_plan::{affected_cargo_steps, cargo_steps};
pub(crate) use cargo_plan::{lint_commands, print_rust_test_plan, test_command};

const GUARD_TEST: &str = "tests/test_spawner_import_guard.py";
const SPAWNER_TEST_INPUTS: &[&str] = &[
    "tests/test_fleet_snapshot.py",
    "tests/test_merge_batch_build.py",
];

/// Project checkout selection into repository lint and test steps.
pub(super) fn plan(
    root: &Path,
    base: &str,
    paths: &[String],
    train: bool,
    joined_windows: bool,
) -> Result<super::gate::Plan> {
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
    let (mut lint, mut checked) = (Vec::new(), Vec::new());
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
        checked = packages(root, paths, full || external_rust, full || requested_full)?
            .into_iter()
            .filter(|package| !package.standalone)
            .map(|package| package.name)
            .collect();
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
        lint = names(true, &main);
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
            // Cargo verifies the sources even when another checkout built the cache last.
            steps.push(step(
                "fleet-spawnd",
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
            ));
            affected.args.push("--fleet-spawnd-prebuilt".into());
        }
        steps.push(affected);
    }
    let owed = crate::per_part_checks::owed(root, &lint, &checked, joined_windows)?;
    steps.extend(
        owed.steps
            .into_iter()
            .map(|(label, args)| Step { label, args }),
    );
    steps.sort_by_key(Step::is_test);
    Ok(super::gate::Plan {
        selection,
        steps,
        pending: owed.not_run,
        _scratch: None,
    })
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
