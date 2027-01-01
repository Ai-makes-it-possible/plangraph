//! What a pull request selects for the planner page and the generated examples, and which jobs
//! its run summary leaves to the merge queue.
use super::bindings::{commit, git};
use super::shared_helper::condition::holds;
use super::{jobs, root, workflow, Regex, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

/// The files pull request #1642 changed; its merge run was the first to test them.
const PR_1642: &str = include_str!("page_paths.txt");

struct Selection {
    outputs: BTreeMap<String, String>,
    skipped: Vec<String>,
}

fn plangraph(repo: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .arg("ci");
    command
}

fn succeed(command: &mut Command) -> String {
    let out = command.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// A repository whose head commit changes exactly `changed`.
fn candidate(changed: &[&str]) -> (tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    // A workspace with no crate: the affected Rust plan of any change is countable and empty.
    let workspace = ("rust/Cargo.toml", "[workspace]\nmembers = []\n");
    let base = commit(dir.path(), &[("README", "base\n"), workspace]);
    let files: Vec<_> = changed.iter().map(|path| (*path, "change\n")).collect();
    let head = commit(dir.path(), &files);
    (dir, base, head)
}

/// Run the pull request selection over a commit of `changed`.
fn pull_request(changed: &[&str]) -> Selection {
    let (dir, base, head) = candidate(changed);
    let range = ["--base", &base, "--head", &head];
    let summary = dir.path().join(".git/summary");
    let report = succeed(
        plangraph(dir.path())
            .args(["select", "--event", "pull_request"])
            .args(range)
            .env("GITHUB_STEP_SUMMARY", &summary),
    );
    Selection {
        outputs: report
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
        skipped: std::fs::read_to_string(summary)
            .unwrap()
            .lines()
            .map(|line| {
                line.strip_prefix("- outside this PR selection: ")
                    .unwrap_or_else(|| panic!("{line}"))
                    .to_owned()
            })
            .collect(),
    }
}

/// Whether the pull request runs the browser job and the PostgreSQL suite.
fn selects(changed: &[&str]) -> (bool, bool) {
    let outputs = pull_request(changed).outputs;
    (
        outputs["browser"] == "true",
        outputs["pytest-postgres"] == "true",
    )
}

#[test]
fn a_page_change_selects_the_browser_job_and_a_generator_input_the_postgres_suite() {
    let files: Vec<_> = PR_1642.lines().collect();
    assert_eq!(selects(&files), (true, true), "#1642");
    let text = [
        "docs/guide.md",
        "changelog.d/x.md",
        "skills/review/SKILL.md",
    ];
    assert_eq!(selects(&text), (false, false));
    for (path, expected) in [
        ("src/plangraph/web/page.css", (true, true)),
        ("src/plangraph/render.py", (true, true)),
        ("src/plangraph/keeper/errors.py", (true, true)),
        ("tests/browser/test_page.py", (true, false)),
        ("tests/fixtures/ui_snapshot.json", (true, false)),
        ("tests/_split_ci_environment.py", (true, false)),
        ("tests/quarantine.json", (true, false)),
        ("rust/plangraph-cli/src/live_page/web.rs", (true, false)),
        ("src/plangraph/keeper/db.py", (false, true)),
        ("examples/plans/orchard.yaml", (false, true)),
        ("tools/split/build_examples.py", (false, true)),
        ("configuration/opencode/providers.json", (false, true)),
    ] {
        assert_eq!(selects(&[path]), expected, "{path}");
    }
}

/// The repository files a Python source imports; a module loads its parents too. In the package an
/// indented import is lazy and not followed; under `tests/` a fixture's import runs with its test.
fn imported(root: &Path, file: &str, source: &str) -> Vec<String> {
    let statement =
        Regex::new(r"(?m)^([ \t]*)(?:from (\.*[\w.]*) import (\([^)]*\)|[^\n(]+)|import ([\w.]+))")
            .unwrap();
    let in_tests = file.starts_with("tests/");
    let mut found = Vec::new();
    for import in statement.captures_iter(source) {
        if !in_tests && !import[1].is_empty() {
            continue;
        }
        let module = import.get(2).or_else(|| import.get(4)).unwrap().as_str();
        let name = module.trim_start_matches('.');
        let dots = module.len() - name.len();
        let mut at = match dots {
            0 if name.split('.').next() == Some("plangraph") => root.join("src"),
            // pytest puts `tests/` on the import path.
            0 if in_tests => root.join("tests"),
            0 => continue,
            _ => root.join(file).ancestors().nth(dots).unwrap().to_owned(),
        };
        let mut candidates = Vec::new();
        for part in name.split('.').filter(|part| !part.is_empty()) {
            at.push(part);
            candidates.extend([at.join("__init__.py"), at.with_extension("py")]);
        }
        // `from package import module` loads the module as well.
        for listed in import.get(3).map_or("", |names| names.as_str()).split(',') {
            let listed = listed.trim_start_matches(['(', ' ', '\n']);
            let listed = listed.split(|c: char| !c.is_alphanumeric() && c != '_');
            if let Some(listed) = listed.take(1).find(|listed| !listed.is_empty()) {
                candidates.push(at.join(listed).with_extension("py"));
            }
        }
        found.extend(candidates.iter().filter(|path| path.is_file()).map(|path| {
            let path = path.strip_prefix(root).unwrap();
            path.to_str().unwrap().to_owned()
        }));
    }
    found
}

/// Each file `tests/browser` and its parent conftests name or import selects the browser job.
#[test]
fn every_file_the_browser_tests_read_selects_the_browser_job() {
    let root = root().canonicalize().unwrap();
    let joined = Regex::new(r#"ROOT((?: / "[^"]+")+)"#).unwrap();
    let quoted = Regex::new(r#""([^"]+)""#).unwrap();
    let mut pending: Vec<String> = std::fs::read_dir(root.join("tests/browser"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".py"))
        .map(|name| format!("tests/browser/{name}"))
        .collect();
    // pytest loads every conftest on the way up to the repository root.
    let parents = Path::new("tests/browser").ancestors().skip(1);
    let conftests = parents.map(|dir| dir.join("conftest.py"));
    let conftests = conftests.filter(|path| root.join(path).is_file());
    pending.extend(conftests.map(|path| path.to_str().unwrap().to_owned()));
    let mut read = BTreeSet::new();
    while let Some(file) = pending.pop() {
        if !read.insert(file.clone()) || !file.ends_with(".py") {
            continue;
        }
        let source = std::fs::read_to_string(root.join(&file)).unwrap();
        let browser = file.starts_with("tests/browser/");
        // The shared conftest and its helpers count for what they import inside `tests/`.
        let helper = !browser && file.starts_with("tests/");
        let found = imported(&root, &file, &source).into_iter();
        pending.extend(found.filter(|path| !helper || path.starts_with("tests/")));
        if !browser {
            continue;
        }
        for path in joined.captures_iter(&source) {
            let parts = quoted.captures_iter(&path[1]);
            let mut path: Vec<_> = parts.map(|part| part[1].to_owned()).collect();
            // `ROOT / "src"` is the import root, whose modules the imports name.
            if path == ["src"] {
                continue;
            }
            if root.join(path.join("/")).is_dir() {
                path.push(String::new());
            }
            pending.push(path.join("/"));
        }
    }
    for known in [
        "tests/fixtures/ui_snapshot.json",
        "vendor/cytoscape.min.js",
        "src/plangraph/render.py",
        "src/plangraph/views_graph.py",
        "src/plangraph/keeper/errors.py",
        "tests/conftest.py",
        "tests/_split_ci_environment.py",
        "tests/_keeper_threads.py",
    ] {
        assert!(read.contains(known), "{known} was not found: {read:?}");
    }
    let empty = tempfile::tempdir().unwrap();
    for path in &read {
        let report = succeed(plangraph(empty.path()).args([
            "select",
            "--event",
            "pull_request",
            "--files",
            path,
        ]));
        assert!(
            report.lines().any(|line| line == "browser=true"),
            "{path} does not select the browser job"
        );
    }
}

/// The names of the suite jobs a full merge run starts that `outputs` leave out.
fn left_to_the_queue(wf: &Value, outputs: &BTreeMap<String, String>) -> Vec<String> {
    let suites = [
        "pytest",
        "pytest-postgres",
        "rust",
        "rust-worker",
        "rust-spike",
        "browser",
        "ui",
        "full",
    ];
    let mut merge = BTreeMap::from(suites.map(|name| (name.to_owned(), "true".to_owned())));
    // The interface follows the change itself, in a merge group too.
    let ui = outputs.get("ui").cloned().unwrap_or_default();
    merge.insert("ui".to_owned(), ui);
    // GitHub gives a job the results of its own needs only; here each of them succeeded.
    let starts = |job: &Value, condition: &str, outputs: &BTreeMap<String, String>| {
        let one = job["needs"].as_str().into_iter();
        let many = job["needs"].as_array().into_iter().flatten();
        let needs = one.chain(many.map(|id| id.as_str().unwrap()));
        let results = needs.map(|id| (format!("{id}.result"), "success".to_owned()));
        let values = outputs.clone().into_iter().chain(results).collect();
        holds(condition, &values)
    };
    let suite = Regex::new(&format!(r"needs\.select\.outputs\.({}) ", suites.join("|"))).unwrap();
    jobs(wf)
        .iter()
        // The pool build is a part of the job `postgres-fixtures`, which is named for both.
        .filter(|(id, _)| *id != "postgres-fixtures-build")
        .map(|(_, job)| job)
        .filter_map(|job| {
            let condition = job["if"].as_str()?;
            // The queue starts the Windows jobs only for historical bases.
            (suite.is_match(condition)
                && !condition.contains("windows-required")
                && starts(job, condition, &merge)
                && !starts(job, condition, outputs))
            .then(|| {
                let name = job["name"].as_str().unwrap().split("${{").next().unwrap();
                let name = name.trim_end().trim_end_matches("(shard").trim_end();
                name.trim_end_matches(':').to_owned()
            })
        })
        .collect()
}

#[test]
#[should_panic(expected = "no result helper.result")]
fn a_condition_over_an_existing_job_outside_its_needs_is_refused() {
    let mut wf = workflow();
    assert!(wf["jobs"]["helper"].is_object());
    wf["jobs"]["pytest"]["needs"] = serde_json::json!(["select"]);
    left_to_the_queue(&wf, &BTreeMap::new());
}

#[test]
fn the_run_summary_names_each_job_left_to_the_merge_queue() {
    let wf = workflow();
    let changes: [&[&str]; 4] = [
        &["docs/guide.md"],
        &["src/plangraph/web/page.css"],
        &["rust/worker/src/lib.rs"],
        &["ui/src/main.tsx"],
    ];
    for changed in changes {
        let selection = pull_request(changed);
        let mut expected = left_to_the_queue(&wf, &selection.outputs);
        let mut named = selection.skipped;
        expected.sort();
        named.sort();
        assert_eq!(named, expected, "{changed:?}");
    }
    let page = pull_request(&["src/plangraph/web/page.css"]).skipped;
    assert!(!page.iter().any(|name| name.starts_with("UI tests")));
    assert!(!page.iter().any(|name| name.contains("Postgres")));
}
