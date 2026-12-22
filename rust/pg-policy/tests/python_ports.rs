#[path = "python_ports/parity.rs"]
mod parity;
use pg_worker_core::git_test_support::command;
use std::{fs, path::Path, process::Command};
const MODULE: &str = "src/plangraph/fixture.py";
const TEST: &str = "tests/test_other_name.py";
const CALLER: &str = "src/plangraph/caller.py";
const PORT: &str = "Port fixture\n\nPorted-From: src/plangraph/fixture.py";

/// Run Git against the fixture repository only.
fn git(root: &Path, args: &[&str]) -> String {
    let output = command(root)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Set up a pre-port tree with a nonconventionally named test.
fn fixture() -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    for dir in ["src/plangraph", "tests", "tools", "rust/pg-policy/src"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    for name in ["line_policy.rs", "python_ports.rs"] {
        fs::write(root.join("rust/pg-policy/src").join(name), "").unwrap();
    }
    fs::write(root.join("tools/new_code_allowlist.txt"), "").unwrap();
    fs::write(
        root.join("tools/new_code_decisions_index.txt"),
        "D-7215 | OPERATOR\n",
    )
    .unwrap();
    fs::write(root.join(MODULE), "def fixture():\n    return 1\n").unwrap();
    fs::write(root.join(TEST), "from plangraph import fixture\n").unwrap();
    fs::write(root.join(CALLER), "from . import fixture\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    (tmp, base)
}

/// Commit the staged fixture and run the same range gate CI uses.
fn check(root: &Path, base: &str, message: &str) -> (bool, String) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "--allow-empty", "-qm", message]);
    let output = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
        .current_dir(root)
        .args(["--base", base])
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8([output.stdout, output.stderr].concat()).unwrap(),
    )
}

#[test]
fn declared_ports_refuse_both_legacy_files_by_path() {
    let (tmp, base) = fixture();
    let (success, diagnostics) = check(tmp.path(), &base, PORT);
    assert!(!success, "{diagnostics}");
    assert!(diagnostics.contains(MODULE), "{diagnostics}");
    assert!(diagnostics.contains(TEST), "{diagnostics}");
}

#[test]
fn removing_the_module_alone_still_refuses_its_tests_and_callers() {
    let (tmp, base) = fixture();
    fs::remove_file(tmp.path().join(MODULE)).unwrap();
    let (success, diagnostics) = check(tmp.path(), &base, PORT);
    assert!(!success, "{diagnostics}");
    assert!(diagnostics.contains(TEST), "{diagnostics}");
    assert!(diagnostics.contains(CALLER), "{diagnostics}");
}

/// Detect literal dynamic imports even when the callee or module name uses alternate syntax.
#[test]
fn removing_the_module_still_refuses_literal_dynamic_callers() {
    let (tmp, _) = fixture();
    let root = tmp.path();
    let callers = [
        (
            "from_alias",
            "from importlib import import_module as load\nload('plangraph.fixture')\n",
        ),
        (
            "from_import",
            "from importlib import import_module\nimport_module('plangraph.fixture')\n",
        ),
        (
            "module_alias",
            "import importlib as il\nil.import_module('plangraph.fixture')\n",
        ),
        (
            "builtin",
            "import builtins\nbuiltins.__import__('plangraph.fixture')\n",
        ),
        (
            "relative",
            "import importlib\nimportlib.import_module('.fixture', package='plangraph')\n",
        ),
        (
            "concatenated",
            "importlib.import_module('plangraph.fix' '' 'ture')\n",
        ),
        (
            "keywords",
            "importlib.import_module(package='plangraph', name='.fix' 'ture')\n",
        ),
        (
            "relative_package",
            "importlib.import_module('.fix' + 'ture', __package__)\n",
        ),
        (
            "relative_parent",
            "importlib.import_module('..fixture', 'plangraph.child')\n",
        ),
    ];
    for (name, source) in callers {
        fs::write(root.join(format!("src/plangraph/{name}.py")), source).unwrap();
    }
    fs::write(
        root.join("src/plangraph/unrelated.py"),
        "from helpers import import_module as load\nload('plangraph.fixture')\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "fixture with dynamic callers"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    fs::remove_file(root.join(MODULE)).unwrap();
    fs::remove_file(root.join(TEST)).unwrap();
    let (success, diagnostics) = check(root, &base, PORT);
    assert!(!success, "{diagnostics}");
    for (name, _) in callers {
        assert!(
            diagnostics.contains(&format!(
                "src/plangraph/{name}.py still imports ported module"
            )),
            "{diagnostics}"
        );
    }
    assert!(
        !diagnostics.contains("src/plangraph/unrelated.py"),
        "{diagnostics}"
    );
}

#[test]
fn a_remaining_caller_must_still_reference_the_module() {
    let (tmp, base) = fixture();
    fs::remove_file(tmp.path().join(TEST)).unwrap();
    let message = format!("{PORT}\nPort-Caller: {CALLER}");
    let (success, diagnostics) = check(tmp.path(), &base, &message);
    assert!(success, "{diagnostics}");
    fs::remove_file(tmp.path().join(CALLER)).unwrap();
    let (success, diagnostics) = check(tmp.path(), &base, "Remove caller");
    assert!(!success, "{diagnostics}");
    assert!(diagnostics.contains(MODULE), "{diagnostics}");
    assert!(diagnostics.contains(CALLER), "{diagnostics}");
}

#[test]
fn a_batch_can_remove_the_legacy_files_in_a_followup_commit() {
    let (tmp, base) = fixture();
    assert!(!check(tmp.path(), &base, PORT).0);
    for path in [MODULE, TEST, CALLER] {
        fs::remove_file(tmp.path().join(path)).unwrap();
    }
    let (success, diagnostics) = check(tmp.path(), &base, "Remove legacy files");
    assert!(success, "{diagnostics}");
}

#[test]
fn report_identifies_live_leftovers_and_rust_counterparts() {
    let (tmp, _) = fixture();
    let root = tmp.path();
    fs::write(
        root.join("rust/pg-policy/python-port-inventory.tsv"),
        format!(
            "{MODULE}\trust/pg-policy/src/main.rs\t{TEST}\trust/pg-policy/tests/language_gate.rs\n"
        ),
    )
    .unwrap();
    for counterpart in ["src/main.rs", "tests/language_gate.rs"] {
        let path = root.join("rust/pg-policy").join(counterpart);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "inventory"]);
    let output = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
        .current_dir(root.join("rust"))
        .arg("--python-ports")
        .output()
        .unwrap();
    let report = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "{report}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        report.contains("PYTHON MODULE src/plangraph/fixture.py"),
        "{report}"
    );
    assert!(
        report.contains("PYTHON TEST tests/test_other_name.py"),
        "{report}"
    );
    assert!(report.contains(CALLER), "{report}");
    assert!(
        report.contains("rust/pg-policy/tests/language_gate.rs"),
        "{report}"
    );
}

#[test]
fn python_edit_d7215_infers_port_paths_and_preserves_historical_commits() {
    let (tmp, base) = fixture();
    let root = tmp.path();
    fs::remove_file(root.join(MODULE)).unwrap();
    let (success, diagnostics) = check(root, &base, "Switch caller\n\nPython-Edit: D-7215 port");
    assert!(!success, "{diagnostics}");
    assert!(diagnostics.contains(MODULE), "{diagnostics}");
    assert!(diagnostics.contains(TEST), "{diagnostics}");

    fs::write(root.join(MODULE), "def fixture():\n    return 2\n").unwrap();
    fs::remove_file(root.join("rust/pg-policy/src/python_ports.rs")).unwrap();
    let (success, diagnostics) = check(root, &base, "Fixture prior to policy");
    assert!(!success, "{diagnostics}");
    let historical_base = git(root, &["rev-parse", "HEAD"]);
    fs::write(root.join(MODULE), "def fixture():\n    return 3\n").unwrap();
    let (success, diagnostics) = check(
        root,
        &historical_base,
        "Old switch\n\nPython-Edit: D-7215 historical",
    );
    assert!(success, "{diagnostics}");
}

#[test]
fn even_an_authorized_edit_cannot_increase_committed_python_lines() {
    let (tmp, base) = fixture();
    fs::write(tmp.path().join(MODULE), "def fixture():\n    return 1\n\n").unwrap();
    let (success, diagnostics) = check(tmp.path(), &base, "Edit\n\nPython-Edit: D-7215 approved");
    assert!(!success, "{diagnostics}");
    assert!(
        diagnostics.contains("committed Python line count grew by 1"),
        "{diagnostics}"
    );
}

#[test]
fn an_indirect_test_declared_by_path_must_be_removed() {
    let (tmp, base) = fixture();
    let root = tmp.path();
    let indirect = "tests/test_indirect.py";
    // The identifying test still has no textual reference to the old module.
    fs::write(root.join(indirect), "def test_tool():\n    assert True\n").unwrap();
    git(root, &["add", indirect]);
    git(root, &["commit", "-qm", "Fixture with indirect test"]);
    let before = git(root, &["rev-parse", "HEAD"]);
    assert_ne!(base, before);
    for path in [MODULE, TEST, CALLER] {
        fs::remove_file(root.join(path)).unwrap();
    }
    let message = format!("{PORT}\nPorted-Test: {indirect}");
    let (success, diagnostics) = check(root, &before, &message);
    assert!(!success, "{diagnostics}");
    assert!(diagnostics.contains(indirect), "{diagnostics}");
}

#[test]
fn a_port_can_reference_files_removed_earlier_in_the_batch() {
    let (tmp, base) = fixture();
    let root = tmp.path();
    for path in [MODULE, TEST, CALLER] {
        fs::remove_file(root.join(path)).unwrap();
    }
    git(root, &["add", "-A"]);
    git(
        root,
        &["commit", "-qm", "Remove legacy implementation and coverage"],
    );
    let message = format!("{PORT}\nPorted-Test: {TEST}");
    let (success, diagnostics) = check(root, &base, &message);
    assert!(success, "{diagnostics}");
}

/// An edited importer that stays in the tree is a caller, not a retired module.
#[test]
fn round_two_infers_deleted_modules_without_requiring_the_edited_caller_to_disappear() {
    let (tmp, base) = fixture();
    fs::remove_file(tmp.path().join(MODULE)).unwrap();
    fs::remove_file(tmp.path().join(TEST)).unwrap();
    fs::write(tmp.path().join(CALLER), "\n").unwrap();
    let (success, report) = check(
        tmp.path(),
        &base,
        "Port fixture\n\nPython-Edit: D-7215 port",
    );
    assert!(success, "{report}");
}

/// A retired package initializer still has callers under its package name.
#[test]
fn round_two_package_init_tracks_imports_of_the_package() {
    let (tmp, _) = fixture();
    let root = tmp.path();
    fs::write(root.join("src/plangraph/__init__.py"), "").unwrap();
    fs::write(root.join(TEST), "import plangraph\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "Package fixture"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    fs::remove_file(root.join("src/plangraph/__init__.py")).unwrap();
    let (success, report) = check(
        root,
        &base,
        "Port\n\nPorted-From: src/plangraph/__init__.py",
    );
    assert!(!success && report.contains(TEST), "{report}");
}

/// The range check catches parent-relative and literal dynamic imports of deleted modules.
#[test]
fn retired_modules_detect_parent_relative_and_dynamic_callers() {
    let (tmp, _) = fixture();
    let root = tmp.path();
    let module = "src/plangraph/pkg/deep/fixture.py";
    let callers = [
        (
            "src/plangraph/pkg/deep/child/sibling.py",
            "from .. import fixture",
        ),
        (
            "src/plangraph/pkg/child/qualified.py",
            "from ..deep.fixture import member",
        ),
        (
            "src/plangraph/dynamic.py",
            r#"module = __import__("plangraph.pkg.deep.fixture")"#,
        ),
    ];
    let unrelated = "src/plangraph/other/child/unrelated.py";
    for (path, source) in callers.into_iter().chain([
        (module, "member = None"),
        (unrelated, "from .. import fixture"),
    ]) {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), format!("{source}\n")).unwrap();
    }
    // The existing conventional-name fixture is unrelated to the nested module.
    fs::remove_file(root.join(TEST)).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "Prepare nested callers"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    fs::remove_file(root.join(module)).unwrap();
    let (success, diagnostics) = check(
        root,
        &base,
        &format!("Port nested module\n\nPorted-From: {module}"),
    );
    assert!(!success, "{diagnostics}");
    for (path, _) in callers {
        assert!(
            diagnostics.contains(&format!("{path} still imports ported module {module}")),
            "{diagnostics}"
        );
    }
    assert!(!diagnostics.contains(unrelated), "{diagnostics}");
}

/// A deletion-only port declaration still runs inferred verification at the tip.
#[test]
fn inferred_ports_accept_bare_decision_and_case_variants() {
    for authority in ["PORT example", "D-7215"] {
        let (tmp, base) = fixture();
        fs::remove_file(tmp.path().join(MODULE)).unwrap();
        let (success, diagnostics) = check(
            tmp.path(),
            &base,
            &format!("Delete module\n\nPython-Edit: {authority}"),
        );
        assert!(
            !success && diagnostics.contains("still imports ported module"),
            "{authority}: {diagnostics}"
        );
    }
}

#[path = "python_ports/import_references.rs"]
mod import_references;
