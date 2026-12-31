//! Select integration targets and unit test filters for an affected Rust check.

use super::Result;
use pg_worker_core::writer_families::python_command;
use regex::Regex;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

/// Find repository tests that explicitly refer to a changed path or module.
pub(super) fn references(root: &Path, paths: &[String]) -> Result<BTreeSet<String>> {
    let mut references = BTreeSet::new();
    if !root.join("tools/preflight.py").is_file() {
        return Ok(references);
    }
    for batch in reference_batches(paths) {
        let output = python_command(None)
            .args(["tools/preflight.py", "brief-tests", "--"])
            .args(batch)
            .current_dir(root)
            .env_remove("GITHUB_OUTPUT")
            .output()
            .map_err(|error| format!("brief-tests: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "brief-tests: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let files = serde_json::from_slice::<Vec<String>>(&output.stdout)
            .map_err(|error| format!("invalid brief test inventory: {error}"))?;
        references.extend(files.into_iter().filter(|file| file.starts_with("rust/")));
    }
    Ok(references)
}

/// Bound both the Python argv and its Git argv, which expands each path to two quoted patterns.
fn reference_batches(mut paths: &[String]) -> impl Iterator<Item = &[String]> {
    const BUDGET: usize = if cfg!(windows) { 28_000 } else { 96_000 };
    std::iter::from_fn(move || {
        if paths.is_empty() {
            return None;
        }
        let mut size = 0;
        let count = paths
            .iter()
            .take_while(|path| {
                size += 4 * path.len() + 32;
                size <= BUDGET
            })
            .count()
            .max(1);
        let (batch, rest) = paths.split_at(count);
        paths = rest;
        Some(batch)
    })
}

/// Integration tests that read every Rust file in the workspace, so any Rust change can break them.
const REPOSITORY_RULE_TESTS: [(&str, &str); 2] = [
    ("rust/worker-core", "executable_fixtures"),
    ("rust/pg-hook", "unix_header"),
];

/// The review-child test crosses the Python adapter, the Rust policy CLI and the native runner.
fn is_review_child_input(path: &str) -> bool {
    path.starts_with("src/plangraph/spawner/")
        || path.starts_with("rust/pg-spawnd/src/")
        || path.starts_with("rust/worker-core/src/run/")
        || matches!(
            path,
            "src/plangraph/routing_support/clients.py" | "rust/plangraph-cli/src/routing_policy.rs"
        )
}

#[derive(Default)]
pub(super) struct Affected {
    pub(super) integration: BTreeSet<String>,
    pub(super) unit: BTreeSet<String>,
}

/// Resolve targets relative to their owning package. Nested test support files
/// select their integration entry points through explicit path and module references.
pub(super) fn targets<'a>(
    root: &Path,
    owner: &str,
    paths: impl Iterator<Item = &'a String>,
) -> Affected {
    let mut selection = Affected::default();
    let directory = format!("{owner}/");
    let mut rust_changed = false;
    let mut review_child_changed = false;
    for path in paths {
        rust_changed |= path.starts_with("rust/") && path.ends_with(".rs");
        review_child_changed |= is_review_child_input(path);
        let Some(relative) = path.strip_prefix(&directory) else {
            continue;
        };
        let Some(stem) = Path::new(relative)
            .file_stem()
            .and_then(|stem| stem.to_str())
        else {
            continue;
        };
        if let Some(test) = relative
            .strip_prefix("tests/")
            .filter(|_| relative.ends_with(".rs"))
        {
            let target = test.split_once('/').map_or(stem, |(target, _)| target);
            let tests = root.join(owner).join("tests");
            if tests.join(format!("{target}.rs")).is_file()
                || tests.join(format!("{target}/main.rs")).is_file()
            {
                selection.integration.insert(target.to_owned());
            } else if let Some(source) = included_unit_source(root, owner, path) {
                selection.unit.extend(unit_test_names(&source));
            }
        } else if relative.starts_with("src/") && relative.ends_with(".rs") {
            let changed = root.join(path);
            if let Ok(source) = std::fs::read_to_string(&changed) {
                selection.unit.extend(unit_test_names(&source));
                if let Ok(sibling) =
                    std::fs::read_to_string(changed.with_file_name(format!("{stem}_tests.rs")))
                {
                    selection.unit.extend(unit_test_names(&sibling));
                }
            }
        }
    }
    if rust_changed {
        for (rule_owner, test) in REPOSITORY_RULE_TESTS {
            if rule_owner == owner && root.join(owner).join(format!("tests/{test}.rs")).is_file() {
                selection.integration.insert(test.to_owned());
            }
        }
    }
    const REVIEW_CHILD_TARGET: &str = "review_prompt_argv_limit";
    if owner == "rust/pg-spawnd"
        && review_child_changed
        && root
            .join(owner)
            .join(format!("tests/{REVIEW_CHILD_TARGET}.rs"))
            .is_file()
    {
        selection.integration.insert(REVIEW_CHILD_TARGET.into());
    }
    selection
}

/// Select support tests only when a source module includes that specific file.
fn included_unit_source(root: &Path, owner: &str, path: &str) -> Option<String> {
    let file = Path::new(path).file_name()?.to_str()?;
    let support = root.join(path);
    let source = std::fs::read_to_string(&support).ok()?;
    unit_test_names(&source).next()?;
    let support = support.canonicalize().ok()?;
    let sources = format!(":(glob){owner}/src/**/*.rs");
    let candidates = pg_worker_core::git::git_bytes(
        root,
        &["grep", "-l", "-z", "-F", "-e", file, "--", &sources],
    )
    .ok()?;
    candidates
        .split(|byte| *byte == 0)
        .filter_map(|path| std::str::from_utf8(path).ok())
        .any(|path| source_includes(&root.join(path), &support))
        .then_some(source)
}

/// Resolve literal include and path directives relative to the declaring source file.
fn source_includes(source: &Path, support: &Path) -> bool {
    static INCLUDE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r##"(?:#\s*\[\s*path\s*=|\binclude\s*!\s*[(\[{])\s*(?:r#*)?"([^"]+)""##)
            .expect("valid Rust include pattern")
    });
    let Some(directory) = source.parent() else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(source) else {
        return false;
    };
    INCLUDE.captures_iter(&text).any(|reference| {
        directory
            .join(&reference[1])
            .canonicalize()
            .is_ok_and(|path| path == support)
    })
}

/// Extract test names to pass as libtest filters, including tests in path-named modules.
fn unit_test_names(source: &str) -> impl Iterator<Item = String> + '_ {
    source
        .split("fn ")
        .scan(false, |test, section| {
            let previous = *test;
            *test = section.split("#[").skip(1).any(|attr| {
                let kind = attr.split(['(', ']']).next().unwrap_or_default();
                kind.rsplit("::").next() == Some("test")
            });
            let name = section.split('(').next().unwrap_or_default().trim();
            Some(
                (previous
                    && !name.is_empty()
                    && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_'))
                .then(|| name.to_owned()),
            )
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Integration support can share a basename with a source module without owning unit tests.
    #[test]
    fn unit_support_selection_follows_the_included_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let owner = "rust/demo";
        pg_worker_core::git::git(root, &["init", "-q"]).unwrap();
        let fixture_test = |name| format!("#[test]\nfn {name}() {{}}\n");
        for (path, contents) in [
            (
                "src/lib.rs",
                "#[path = \"replay.rs\"]\nmod replay;\ninclude!(\"../tests/support/included.rs\");\n#[path = \"../tests/support/shared.rs\"]\nmod shared;\n".to_owned(),
            ),
            ("src/replay.rs", String::new()),
            (
                "tests/harness.rs",
                "#[path = \"support/replay.rs\"]\nmod replay;\n".to_owned(),
            ),
            ("tests/support/replay.rs", fixture_test("integration")),
            ("tests/support/included.rs", fixture_test("included")),
            ("tests/support/shared.rs", fixture_test("shared")),
        ] {
            let file = root.join(owner).join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, contents).unwrap();
        }
        pg_worker_core::git::git(root, &["add", "."]).unwrap();
        let changed = [
            format!("{owner}/tests/harness.rs"),
            format!("{owner}/tests/support/replay.rs"),
            format!("{owner}/tests/support/included.rs"),
            format!("{owner}/tests/support/shared.rs"),
        ];
        let selected = targets(root, owner, changed.iter());
        assert_eq!(selected.integration, BTreeSet::from(["harness".into()]));
        assert_eq!(
            selected.unit,
            BTreeSet::from(["included".into(), "shared".into()])
        );
    }

    /// A review child runs in the Rust workspace job when its launch path changes.
    #[test]
    fn affected_review_child_follows_the_spawner() {
        let root = tempfile::tempdir().unwrap();
        let owner = "rust/pg-spawnd";
        let target = "review_prompt_argv_limit";
        let tests = root.path().join(owner).join("tests");
        std::fs::create_dir_all(&tests).unwrap();
        std::fs::write(tests.join(format!("{target}.rs")), "").unwrap();
        let package = super::super::Package {
            manifest: format!("{owner}/Cargo.toml"),
            name: "pg-spawnd".into(),
            standalone: false,
            lint: false,
        };
        for (changed, expected) in [
            ("rust/pg-train-model/src/lib.rs", false),
            ("src/plangraph/spawner/runner.py", true),
            ("rust/pg-spawnd/src/spawn.rs", true),
            ("src/plangraph/routing_support/clients.py", true),
            ("rust/plangraph-cli/src/routing_policy.rs", true),
            ("rust/worker-core/src/run/supervisor.rs", true),
        ] {
            let steps = super::super::affected_cargo_steps(
                root.path(),
                &[changed.into()],
                &BTreeSet::new(),
                std::slice::from_ref(&package),
            );
            let selected = steps.iter().any(|step| {
                step.args.starts_with(&["cargo".into(), "test".into()])
                    && step.args.windows(2).any(|args| args == ["-p", "pg-spawnd"])
                    && step.args.windows(2).any(|args| args == ["--test", target])
            });
            assert_eq!(selected, expected, "{changed}");
        }
    }

    /// The routed Keeper fixture needs a checkout binary even when the Cargo target is empty.
    #[test]
    fn affected_keeper_events_plan_builds_its_spawner_binary() {
        let root = tempfile::tempdir().unwrap();
        let owner = "rust/plangraph-cli";
        let test_root = root.path().join(owner).join("tests");
        std::fs::create_dir_all(&test_root).unwrap();
        for target in ["keeper_events", "keeper_priority_range"] {
            std::fs::write(test_root.join(format!("{target}.rs")), "").unwrap();
        }
        let package = super::super::Package {
            manifest: format!("{owner}/Cargo.toml"),
            name: "plangraph-cli".into(),
            standalone: false,
            lint: false,
        };
        for (changed, target) in [
            (
                "keeper_events/part_credit_fixture_route.rs",
                "keeper_events",
            ),
            ("keeper_priority_range.rs", "keeper_priority_range"),
        ] {
            let steps = super::super::affected_cargo_steps(
                root.path(),
                &[format!("{owner}/tests/{changed}")],
                &BTreeSet::new(),
                std::slice::from_ref(&package),
            );
            let mut expected = Vec::new();
            if cfg!(unix) && target == "keeper_events" {
                expected.push(vec![
                    "cargo",
                    "build",
                    "--locked",
                    "--manifest-path",
                    "rust/Cargo.toml",
                    "-p",
                    "pg-spawnd",
                    "--bin",
                    "pg-spawnd",
                ]);
            }
            expected.push(vec![
                "cargo",
                "test",
                "--manifest-path",
                "rust/Cargo.toml",
                "-p",
                "plangraph-cli",
                "--no-fail-fast",
                "--test",
                target,
            ]);
            let commands: Vec<_> = steps.into_iter().map(|step| step.args).collect();
            assert_eq!(commands, expected, "{target}");
        }
    }

    /// A train-sized diff must find references from both ends of the path list.
    #[test]
    fn train_sized_diff_finds_references_across_batches() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let count = if cfg!(windows) { 1_200 } else { 8_000 };
        let mut changed = (0..count)
            .map(|index| format!("src/{}/{index:04}-{}.rs", "d".repeat(120), "f".repeat(120)))
            .collect::<Vec<_>>();
        changed[0] = "rust-toolchain.toml".into();
        changed.push("tools/preflight.py".into());
        let found = references(&root, &changed).unwrap();
        assert_eq!(
            found,
            references(
                &root,
                &["rust-toolchain.toml".into(), "tools/preflight.py".into()]
            )
            .unwrap()
        );
        assert!(found.contains("rust/pg-spawnd/tests/toolchain_pin.rs"));
        assert!(found.contains("rust/worker-core/tests/public_scrub.rs"));
    }

    /// A changed Rust file anywhere selects the repository rule tests of the packages that own them.
    #[test]
    fn any_rust_change_includes_the_repository_rule_tests() {
        let dir = tempfile::tempdir().unwrap();
        for (owner, test) in REPOSITORY_RULE_TESTS {
            std::fs::create_dir_all(dir.path().join(owner).join("tests")).unwrap();
            std::fs::write(dir.path().join(owner).join(format!("tests/{test}.rs")), "").unwrap();
        }
        let changed = ["rust/other/src/lib.rs".to_owned()];
        let selected = targets(dir.path(), "rust/worker-core", changed.iter());
        assert_eq!(
            selected.integration.into_iter().collect::<Vec<_>>(),
            ["executable_fixtures"]
        );
        let selected = targets(dir.path(), "rust/pg-hook", changed.iter());
        assert_eq!(
            selected.integration.into_iter().collect::<Vec<_>>(),
            ["unix_header"]
        );
        let docs = ["docs/a.md".to_owned()];
        assert!(targets(dir.path(), "rust/pg-hook", docs.iter())
            .integration
            .is_empty());
    }
}
