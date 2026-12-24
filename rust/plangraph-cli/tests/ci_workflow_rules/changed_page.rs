//! Replays of the workflow step that runs the Python tests reading a changed page.
use std::path::PathBuf;
use std::process::{Command, Output};

use regex::Regex;

use crate::{python_inputs::test_python, root, step_named, workflow};

const STEP: &str = "Python tests that read a changed page";
/// What a lister of a folder calls, whatever it calls it on.
const LISTING: &str = r"(glob|iterdir|listdir|scandir|walk)\(";

/// Run pytest as a printer of its options and arguments that exits with `status`.
fn printed(status: &str) -> String {
    format!("python() {{ printf 'options %s\\n' \"${{PYTEST_ADDOPTS-}}\"; printf 'ran %s\\n' \"$@\"; return {status}; }}\nguard_ids() {{ printf '%s\\n' --deselect=guard; }}")
}

/// A throwaway checkout in which the page step runs.
struct Checkout(tempfile::TempDir);

impl Checkout {
    fn new() -> Self {
        let checkout = Self(tempfile::tempdir().unwrap());
        checkout.git(&["init", "-q"]);
        checkout
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::create_dir_all(self.path(name).parent().unwrap()).unwrap();
        std::fs::write(self.path(name), text).unwrap();
    }

    /// Copy a file of this repository to the same place.
    fn copy(&self, name: &str) {
        self.write(name, &std::fs::read_to_string(root().join(name)).unwrap());
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=ci", "-c", "user.email=ci@example.invalid"])
            .args(args)
            .current_dir(self.0.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// Commit a change of `page` and run the step over it as `bounded-step` does, after `shell`.
    fn run(&self, page: &str, shell: &str, mode: &str, prepare: impl Fn(&mut Command)) -> Output {
        self.git(&["add", "."]);
        self.git(&["commit", "--allow-empty", "-qm", "base"]);
        let base = self.git(&["rev-parse", "HEAD"]);
        let text = std::fs::read_to_string(self.path(page)).unwrap();
        self.write(page, &(text + "\n"));
        self.git(&["commit", "-qam", "change"]);
        let wf = workflow();
        let step = step_named(&wf["jobs"]["pytest"], STEP).unwrap();
        let command = step["with"]["command"].as_str().unwrap();
        let mut bash = Command::new("bash");
        bash.args(["-euo", "pipefail", "-c"])
            .arg(format!("{shell}\n{command}"))
            .current_dir(self.0.path())
            .env("BASE_SHA", base)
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
    let partition = &partition[..partition.find("} | sort -u)").unwrap()];
    assert!(command.contains(partition), "{partition}");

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
        checkout.write(name, "PAGE = 'SPAWNER.md'\n");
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

/// A listing of the test files that fails ends the step; it does not read as "no test names the page".
#[test]
fn a_failed_test_inventory_ends_the_page_step_red() {
    let checkout = Checkout::new();
    checkout.write("docs/PAGE.md", "page\n");
    checkout.write("tests/test_reader.py", "PAGE = 'PAGE.md'\n");
    assert!(ran(&checkout.green("docs/PAGE.md"), "tests/test_reader.py"));
    let broken = format!(
        "git() {{ if [ \"$1\" = ls-files ]; then return 128; fi; command git \"$@\"; }}\n{}",
        printed("0")
    );
    let out = checkout.run("docs/PAGE.md", &broken, "", |_| {});
    assert_eq!(out.status.code(), Some(128), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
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
    let listing = Regex::new(LISTING).unwrap();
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
        if general && text.contains("changelog.d") && listing.is_match(&text) {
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
    for (name, text) in [
        (
            "tests/test_bound_folder.py",
            "FOLDER = ROOT / 'changelog.d'\nALL = FOLDER.iterdir()\n",
        ),
        (
            "tests/hooks/test_os_listing.py",
            "ALL = os.listdir('changelog.d')\n",
        ),
    ] {
        checkout.write(name, text);
        readers.push(name.to_owned());
    }
    // It names one other fragment and lists nothing.
    let single = "tests/test_one_fragment.py";
    checkout.write(single, "PAGE = 'changelog.d/OTHER.md'\n");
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
    checkout.write("pytest.ini", "[pytest]\n");
    checkout.write("docs/PAGE.md", "page\n");
    let reader = "tests/test_reader.py";
    let guard = "--deselect=tests/test_reader.py::test_guard";
    let guarded = "PAGE = 'PAGE.md'\ndef test_guard():\n    assert PAGE\n";
    let empty = "PAGE = 'PAGE.md'\n";
    let skipped =
        "import pytest\npytest.skip('elsewhere', allow_module_level=True)\nPAGE = 'PAGE.md'\n";
    for (text, mode, code) in [
        (guarded, "required", 0),
        (empty, "required", 5),
        (skipped, "required", 5),
        (empty, "", 5),
    ] {
        checkout.write(reader, text);
        let shell =
            "python() { \"$REAL_PYTHON\" \"$@\"; }\nguard_ids() { printf '%s\\n' \"$GUARD\"; }";
        let out = checkout.run("docs/PAGE.md", shell, mode, |bash| {
            test_python::copy_command_env(&python, bash);
            bash.env("REAL_PYTHON", python.get_program())
                .env("GUARD", guard)
                .env("PYTHONDONTWRITEBYTECODE", "1")
                .env_remove("PYTEST_SHARD");
        });
        assert_eq!(out.status.code(), Some(code), "{text:?} {mode}: {out:?}");
        // Only the collection without the deselection names the guard: the run itself held no test.
        let printed = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            printed.contains("tests/test_reader.py::test_guard"),
            text == guarded,
            "{printed}"
        );
    }
}
