//! What a pull request selects for the planner page and the generated examples, and which jobs
//! its run summary leaves to the merge queue.
use super::bindings::{commit, git};
use super::{jobs, workflow, Regex, Value};
use pg_worker_core::executable_test_support::write_ready_script;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

const EXAMPLES: &str = "tests/test_split_examples.py::test_generated_files_are_up_to_date";
/// The files pull request #1642 changed; its merge run was the first to test them.
const PR_1642: &str = include_str!("page_paths.txt");

struct Selection {
    outputs: BTreeMap<String, String>,
    guards: Vec<String>,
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
    let base = commit(dir.path(), &[("README", "base\n")]);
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
    let ids = succeed(plangraph(dir.path()).arg("tree-guard-ids").args(range));
    Selection {
        outputs: report
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
        guards: ids.lines().map(str::to_owned).collect(),
        skipped: std::fs::read_to_string(summary)
            .unwrap()
            .lines()
            .map(|line| {
                line.strip_prefix("- runs only in the merge queue: ")
                    .unwrap_or_else(|| panic!("{line}"))
                    .to_owned()
            })
            .collect(),
    }
}

/// Whether the pull request runs the browser job and the examples test.
fn selects(changed: &[&str]) -> (bool, bool) {
    let selection = pull_request(changed);
    let examples = selection.guards.iter().any(|id| id == EXAMPLES);
    if examples {
        assert_eq!(selection.outputs["tree-guard-mode"], "required");
        assert_eq!(selection.outputs["pytest"], "true", "the guard's job");
    }
    (selection.outputs["browser"] == "true", examples)
}

#[test]
fn a_page_change_selects_the_browser_job_and_a_generator_input_the_examples_test() {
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
        ("tests/browser/test_page.py", (true, false)),
        ("rust/plangraph-cli/src/live_page/web.rs", (true, false)),
        ("src/plangraph/keeper/db.py", (false, true)),
        ("examples/batch/demo-source.md", (false, true)),
        ("tools/split/build_examples.py", (false, true)),
        ("configuration/opencode/providers.json", (false, true)),
    ] {
        assert_eq!(selects(&[path]), expected, "{path}");
    }
}

/// Evaluate a job `if` made of comparisons of select outputs, `&&`, `||` and parentheses.
fn holds(expression: &str, outputs: &BTreeMap<String, String>) -> bool {
    let comparison = Regex::new(r"needs\.select\.outputs\.([a-z-]+) (==|!=) '([a-z]*)'").unwrap();
    let mut text = comparison
        .replace_all(expression, |found: &regex::Captures| {
            let value = outputs.get(&found[1]).map_or("", String::as_str);
            u8::from((value == &found[3]) == (&found[2] == "==")).to_string()
        })
        .replace(' ', "");
    let flat = |text: &str| {
        text.split("||")
            .any(|all| all.split("&&").all(|value| value == "1"))
    };
    let group = Regex::new(r"\(([01&|]+)\)").unwrap();
    while group.is_match(&text) {
        text = group
            .replace(&text, |found: &regex::Captures| {
                u8::from(flat(&found[1])).to_string()
            })
            .into_owned();
    }
    assert!(
        text.chars().all(|c| "01&|".contains(c)),
        "unread condition: {expression}"
    );
    flat(&text)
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
        "full",
    ];
    let merge = suites.map(|name| (name.to_owned(), "true".to_owned()));
    let merge = BTreeMap::from(merge);
    let suite = Regex::new(&format!(r"needs\.select\.outputs\.({}) ", suites.join("|"))).unwrap();
    jobs(wf)
        .values()
        .filter_map(|job| {
            let condition = job["if"].as_str()?;
            // The queue starts the Windows jobs only for historical bases.
            (suite.is_match(condition)
                && !condition.contains("windows-required")
                && holds(condition, &merge)
                && !holds(condition, outputs))
            .then(|| {
                let name = job["name"].as_str().unwrap().split("${{").next().unwrap();
                let name = name.trim_end().trim_end_matches("(shard").trim_end();
                name.trim_end_matches(':').to_owned()
            })
        })
        .collect()
}

#[test]
fn the_run_summary_names_each_job_left_to_the_merge_queue() {
    let wf = workflow();
    let changes: [&[&str]; 3] = [
        &["docs/guide.md"],
        &["src/plangraph/web/page.css"],
        &["rust/worker/src/lib.rs"],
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
    assert!(page.contains(&"Python tests, Postgres keeper: contract and storage".to_owned()));
}

/// The examples guard runs against the authorized database, or else a cluster it starts itself.
#[test]
fn the_examples_guard_hands_pytest_a_database() {
    let (dir, base, head) = candidate(&["examples/snapshot.json"]);
    let tools = dir.path().join(".git/tools");
    std::fs::create_dir(&tools).unwrap();
    for (name, body) in [
        ("initdb", ""),
        ("postgres", "exec sleep 60"),
        ("pg_isready", ""),
        ("createdb", ""),
    ] {
        let script = format!("#!/bin/sh\n[ -n \"${{FIXTURE:-}}\" ] || exit 0\n{body}\n");
        write_ready_script(&tools, name, &script);
    }
    let python = write_ready_script(
        &tools,
        "python",
        "#!/bin/sh\n[ -n \"${FIXTURE:-}\" ] || exit 0\nprintf '%s|%s|%s' \"$PG_DSN\" \"${PG_SCHEMA:-}\" \"${PG_KEEPER_BACKEND:-}\" > \"$SEEN\"\nfor arg do\n case $arg in --junitxml=*) printf '%s' \"$REPORT\" > \"${arg#*=}\";; esac\ndone\n",
    );
    let cases: String = [
        ("test_spawner_utf8", "test_spawner_ast"),
        (
            "test_check_file_size",
            "test_malformed_batch_header_refuses",
        ),
        ("test_check_new_code_lang", "test_rust_crate_passes"),
        (
            "test_check_changelog_docs",
            "test_code_change_without_changelog_fails",
        ),
        ("test_split_examples", "test_generated_files_are_up_to_date"),
    ]
    .iter()
    .map(|(module, name)| format!("<testcase classname=\"tests.{module}\" name=\"{name}\"/>"))
    .collect();
    for (run, authorized) in [None, Some("postgresql://authorized/test")]
        .into_iter()
        .enumerate()
    {
        let seen = tools.join(format!("seen-{run}"));
        let mut command = plangraph(dir.path());
        command
            .args(["run-tree-guards", "--base", &base, "--head", &head])
            .arg("--python")
            .arg(&python)
            .arg("--receipt")
            .arg(tools.join(format!("receipt-{run}")))
            .env("FIXTURE", "1")
            .env("SEEN", &seen)
            .env(
                "REPORT",
                format!("<testsuites><testsuite>{cases}</testsuite></testsuites>"),
            )
            .env("PG_SCHEMA", "inherited")
            .env("PG_KEEPER_BACKEND", "sqlite");
        match authorized {
            Some(dsn) => command.env("PLANGRAPH_TEST_PG_DSN", dsn),
            None => command.env("PG_BIN", &tools),
        };
        succeed(&mut command);
        let seen = std::fs::read_to_string(seen).unwrap();
        match authorized {
            Some(dsn) => assert_eq!(seen, format!("{dsn}||")),
            None => assert!(
                seen.starts_with("postgresql://postgres@/keeper?host=") && seen.ends_with("||"),
                "{seen}"
            ),
        }
    }
}
