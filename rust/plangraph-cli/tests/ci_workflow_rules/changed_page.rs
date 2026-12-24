//! Replays of the workflow steps that list Python test files, the changed-page step first.
use std::path::PathBuf;
use std::process::{Command, Output};

use regex::Regex;

use crate::{
    bindings::{git, write},
    python_inputs::test_python,
    root, step_named, workflow,
};

const STEP: &str = "Python tests that read a changed page";
/// Every way a test lists a folder. The list is this test's own, so the workflow's expression has
/// to match each spelling.
const LISTINGS: [&str; 6] = [
    "glob(", "rglob(", "iterdir(", "listdir(", "scandir(", "walk(",
];

/// Run pytest as a printer of its options and arguments that exits with `status`.
fn printed(status: &str) -> String {
    format!("python() {{ printf 'options %s\\n' \"${{PYTEST_ADDOPTS-}}\"; printf 'ran %s\\n' \"$@\"; return {status}; }}\nguard_ids() {{ printf '%s\\n' --deselect=guard; }}")
}

/// A throwaway checkout in which the page step runs.
struct Checkout(tempfile::TempDir);

impl Checkout {
    fn new() -> Self {
        let checkout = Self(tempfile::tempdir().unwrap());
        git(checkout.0.path(), &["init", "-q"]);
        checkout
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        write(&self.path(name), text);
    }

    /// Copy a file of this repository to the same place.
    fn copy(&self, name: &str) {
        self.write(name, &std::fs::read_to_string(root().join(name)).unwrap());
    }

    /// Commit every file of the checkout and name the commit.
    fn commit(&self) -> String {
        git(self.0.path(), &["add", "."]);
        git(
            self.0.path(),
            &["commit", "--allow-empty", "-qm", "fixture"],
        );
        git(self.0.path(), &["rev-parse", "HEAD"])
    }

    /// Run `script` as `bounded-step` does, after `shell`.
    fn bash(&self, shell: &str, script: &str) -> Command {
        let mut bash = Command::new("bash");
        bash.args(["-euo", "pipefail", "-c"])
            .arg(format!("{shell}\n{script}"))
            .current_dir(self.0.path());
        bash
    }

    /// Commit a change of `page` and run the page step over it, after `shell`.
    fn run(&self, page: &str, shell: &str, mode: &str, prepare: impl Fn(&mut Command)) -> Output {
        let base = self.commit();
        let text = std::fs::read_to_string(self.path(page)).unwrap();
        self.write(page, &(text + "\n"));
        self.commit();
        let wf = workflow();
        let step = step_named(&wf["jobs"]["pytest"], STEP).unwrap();
        let mut bash = self.bash(shell, step["with"]["command"].as_str().unwrap());
        bash.env("BASE_SHA", base)
            .env("CANDIDATE_SHA", "fixture-head")
            .env("PLANGRAPH_CI_BIN", "guard_ids")
            .env("TREE_GUARD_MODE", mode)
            .env_remove("PYTEST_ADDOPTS");
        prepare(&mut bash);
        bash.output().unwrap()
    }

    /// The output of a run that must be green, with a pytest that passes.
    fn green(&self, page: &str) -> String {
        let out = self.run(page, &printed("0"), "", |_| {});
        assert!(out.status.success(), "{page}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }
}

fn ran(output: &str, file: &str) -> bool {
    output.lines().any(|line| line == format!("ran {file}"))
}

/// A narrowed queue run executes the general Python test files that name a changed page, nested folders
/// included. The pages and the test files that read them are copies of the real ones.
#[test]
fn a_changed_page_runs_the_python_tests_that_read_it() {
    let wf = workflow();
    let general = &wf["jobs"]["pytest"];
    let step = step_named(general, STEP).unwrap();
    assert_eq!(
        step["if"],
        "${{ matrix.shard == 0 && github.event_name == 'merge_group' && needs.select.outputs.full != 'true' }}"
    );
    // A shard value would drop most of the selected tests.
    assert_eq!(step["env"]["PYTEST_SHARD"], "");
    assert_eq!(
        step["env"]["TREE_GUARD_MODE"],
        "${{ needs.select.outputs.tree-guard-mode }}"
    );
    assert_eq!(step["env"]["CANDIDATE_SHA"], "${{ github.sha }}");
    let command = step["with"]["command"].as_str().unwrap();
    // The page step leaves the same files to the database shards as the step before it.
    let whole = step_named(general, "pytest (affected_tests.py run)").unwrap();
    let whole = whole["with"]["command"].as_str().unwrap();
    let partition = &whole[whole.find("explicit_pg=(").unwrap()..];
    let last = "mapfile -t keeper_files";
    let partition = &partition[..partition.find(last).unwrap() + last.len()];
    for line in partition.lines().map(str::trim) {
        assert!(line.starts_with('#') || command.contains(line), "{line}");
    }

    let checkout = Checkout::new();
    let page = "docs/SPAWNER.md";
    let by_path = "tests/test_quota_pause_target.py";
    let by_parts = "tests/test_spawner_docs_contract.py";
    let other = "tests/test_turn_budget_fallback_docs.py";
    let nested = "tests/hooks/test_bash_guard_tests_rule.py";
    let globbing = "tests/test_changelog_fragments.py";
    for name in [
        page,
        by_path,
        by_parts,
        other,
        nested,
        globbing,
        "docs/turn-budget-hook.md",
        "docs/TESTING.md",
    ] {
        checkout.copy(name);
    }
    // A keeper file and a browser test that name the page belong to other jobs.
    let elsewhere = ["tests/test_keeper_page.py", "tests/browser/test_page.py"];
    for name in elsewhere {
        checkout.write(name, "SPAWNER.md\n");
    }
    let output = checkout.green(page);
    assert!(ran(&output, by_path) && ran(&output, by_parts), "{output}");
    assert!(!ran(&output, other) && !ran(&output, globbing), "{output}");
    assert!(elsewhere.iter().all(|file| !ran(&output, file)), "{output}");
    let output = checkout.green("docs/turn-budget-hook.md");
    assert!(ran(&output, other) && !ran(&output, by_path), "{output}");
    let output = checkout.green("docs/TESTING.md");
    assert!(ran(&output, nested), "{output}");
    // The tree guards of the step before are not run again, and a failure stays one.
    for (status, success) in [("0", true), ("1", false)] {
        let out = checkout.run(page, &printed(status), "required", |_| {});
        assert_eq!(out.status.success(), success, "{status}: {out:?}");
        let output = String::from_utf8(out.stdout).unwrap();
        assert!(output.contains("--deselect=guard"), "{output}");
    }
    // A change without a page starts no Python.
    assert_eq!(checkout.green(by_path), "No page changed.\n");
}

/// Every command that builds or searches a list ends the step red when it fails. Only a search
/// that finds nothing is not a failure.
#[test]
fn a_failed_command_ends_the_page_step_red() {
    let checkout = Checkout::new();
    let fragment = "changelog.d/ITEM.md";
    let reader = "tests/test_reader.py";
    checkout.write(fragment, "- one\n");
    checkout.write(reader, "changelog.d/ITEM.md iterdir(\n");
    assert!(ran(&checkout.green(fragment), reader));
    let git = |command: &str| {
        format!("git() {{ if [ \"$1\" = {command} ]; then return 128; fi; command git \"$@\"; }}")
    };
    // One pattern for the arguments of each search the step makes.
    let grep = [
        r"*keeper_util*",
        r"-vE\ *",
        r"-lF\ -f\ *",
        r"\^changelog*",
        r"-lF\ changelog.d\ *",
        r"*scandir*",
    ]
    .map(|arguments| {
        format!("grep() {{ case \"$*\" in {arguments}) return 2;; esac; command grep \"$@\"; }}")
    });
    let others = [
        git("diff"),
        git("ls-files"),
        "sed() { return 2; }".to_owned(),
        "sort() { return 2; }".to_owned(),
        "comm() { return 2; }".to_owned(),
    ];
    for broken in others.iter().chain(&grep) {
        let shell = format!("{broken}\n{}", printed("0"));
        let out = checkout.run(fragment, &shell, "", |_| {});
        assert!(!out.status.success(), "{broken}: {out:?}");
        assert!(out.stdout.is_empty(), "{broken}: {out:?}");
    }
}

/// The pytest jobs' own steps list their test files the same way: a failed command ends them red
/// before pytest starts, so no file drops out of a green run.
#[test]
fn a_failed_listing_ends_every_pytest_list_step_red() {
    let checkout = Checkout::new();
    checkout.write("tests/test_keeper_page.py", "\n");
    checkout.write("tests/test_reader.py", "\n");
    let base = checkout.commit();
    let grep = |arguments: &str| {
        format!("grep() {{ case \"$*\" in {arguments}) return 2;; esac; command grep \"$@\"; }}")
    };
    let keeper = [grep("*keeper_util*"), "sort() { return 2; }".to_owned()];
    let general = [
        "git() { if [ \"$1\" = ls-files ]; then return 128; fi; command git \"$@\"; }".to_owned(),
        grep(r"-vE\ *"),
        "comm() { return 2; }".to_owned(),
    ];
    let both: Vec<_> = keeper.iter().chain(&general).cloned().collect();
    let wf = workflow();
    for (job, step, broken) in [
        ("pytest", "pytest (affected_tests.py run)", &both[..]),
        (
            "pytest-postgres",
            "pytest (affected_tests.py run, contract suite + keeper storage tests on Postgres)",
            &keeper[..],
        ),
        ("pytest-postgres", "Check nonempty collection", &keeper[..]),
    ] {
        let step = step_named(&wf["jobs"][job], step).unwrap();
        let script = step["with"]["command"]
            .as_str()
            .unwrap()
            .replace("${{ needs.select.outputs.full }}", "false");
        let run = |broken: &str| {
            let shell = format!("{broken}\npython() {{ printf 'ran %s\\n' \"$@\"; }}");
            checkout
                .bash(&shell, &script)
                .env("BASE_SHA", &base)
                .env("GITHUB_EVENT_NAME", "merge_group")
                .env("DURATIONS_ARTIFACT", "")
                .env("SHARD_DURATIONS_INPUT", "")
                .env_remove("TREE_GUARD_MODE")
                .output()
                .unwrap()
        };
        let green = run("");
        assert!(green.status.success(), "{job}: {green:?}");
        assert!(!green.stdout.is_empty(), "{job}: {green:?}");
        for broken in broken {
            let out = run(broken);
            assert!(!out.status.success(), "{job} {broken}: {out:?}");
            assert!(out.stdout.is_empty(), "{job} {broken}: {out:?}");
        }
    }
}

/// A changed fragment runs every general test that names the fragment folder and lists a folder,
/// whatever it calls the listing on.
#[test]
fn a_changed_fragment_runs_every_test_that_lists_the_fragment_folder() {
    let checkout = Checkout::new();
    checkout.write("changelog.d/ITEM.md", "- one\n");
    let out = Command::new("git")
        .args(["ls-files", "-z", "tests/**/test_*.py", "tests/test_*.py"])
        .current_dir(root())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let keeper =
        Regex::new(r"keeper_util|door_util|plangraph\.keeper|from plangraph import").unwrap();
    let mut readers = Vec::new();
    for name in String::from_utf8(out.stdout)
        .unwrap()
        .split_terminator('\0')
    {
        let text = std::fs::read_to_string(root().join(name)).unwrap();
        let general = !["tests/browser/", "tests/contract/", "tests/test_keeper_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
            && !keeper.is_match(&text);
        let lists = LISTINGS.iter().any(|spelling| text.contains(spelling));
        if general && text.contains("changelog.d") && lists {
            checkout.copy(name);
            readers.push(name.to_owned());
        }
    }
    for known in [
        "tests/test_changelog_fragments.py",
        "tests/test_spawner_run_tree.py",
    ] {
        assert!(readers.iter().any(|name| name == known), "{known}");
    }
    // One reader for each spelling, which it holds alone. The step only searches the text.
    for spelling in LISTINGS {
        let name = format!("tests/test_lists_by_{}.py", spelling.trim_end_matches('('));
        checkout.write(&name, &format!("changelog.d {spelling})\n"));
        readers.push(name);
    }
    // It names one other fragment and lists nothing.
    let single = "tests/test_one_fragment.py";
    checkout.write(single, "changelog.d/OTHER.md\n");
    let output = checkout.green("changelog.d/ITEM.md");
    assert!(readers.iter().all(|name| ran(&output, name)), "{output}");
    assert!(!ran(&output, single), "{output}");
}

/// With the real pytest, "no tests collected" is green only when the deselected tree guards are all the
/// readers hold.
#[test]
fn the_page_step_accepts_zero_tests_only_when_the_tree_guards_were_all_of_them() {
    let python = test_python::command();
    let checkout = Checkout::new();
    // A test file of this repository that needs only the standard library, and the page it reads.
    let reader = "tests/test_turn_budget_fallback_docs.py";
    let page = "docs/turn-budget-hook.md";
    checkout.copy(reader);
    checkout.copy(page);
    // Every test of the reader stands for a tree guard: the step before already ran it.
    let guard = format!("--deselect={reader}");
    let test = "::test_native_workstation_acceptance_is_not_claimed_by_builder_docs";
    let plain = "[pytest]\n";
    // A selection that no test matches: nothing is collected for a reason besides the guards.
    let nothing = "[pytest]\naddopts = -k no_such_test\n";
    for (config, mode, code) in [
        (plain, "required", 0),
        (nothing, "required", 5),
        (nothing, "", 5),
    ] {
        checkout.write("pytest.ini", config);
        let shell =
            "python() { \"$REAL_PYTHON\" \"$@\"; }\nguard_ids() { printf '%s\\n' \"$GUARD\"; }";
        let out = checkout.run(page, shell, mode, |bash| {
            test_python::copy_command_env(&python, bash);
            bash.env("REAL_PYTHON", python.get_program())
                .env("GUARD", &guard)
                .env("PYTHONDONTWRITEBYTECODE", "1")
                .env_remove("PYTEST_SHARD");
        });
        assert_eq!(out.status.code(), Some(code), "{config:?} {mode}: {out:?}");
        // Only the collection without the deselection names a test: the run itself held none.
        let printed = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            printed.contains(&format!("{reader}{test}")),
            config == plain,
            "{printed}"
        );
    }
}
