//! Selection and gate verdict of the interface's own checks.

use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
};

use regex::Regex;
use serde_json::{json, Value};

use super::{gate, selection};

/// Where the paths lead that the files below `folder` write as `..` strings and that leave ui/.
/// A string is read from the file's folder, as an import or a URL, and from ui/, where the
/// commands run. A string with a placeholder cannot be followed and is reported as written.
fn leading_out(root: &Path, folder: &Path, found: &mut BTreeSet<String>) {
    let quoted = Regex::new(r#"["'`](\.\.(?:/[^"'`\n]*)?)["'`]"#).unwrap();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if !["node_modules", "dist", "test-results", "playwright-report"].contains(&&*name) {
                leading_out(root, &path, found);
            }
            continue;
        }
        if name == "package-lock.json" || name.ends_with(".md") {
            continue;
        }
        let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
        let own = path.parent().unwrap().strip_prefix(root).unwrap();
        for written in quoted.captures_iter(&text).map(|hit| hit[1].to_owned()) {
            if written.contains("${") {
                found.insert(written);
                continue;
            }
            for (base, folders_count) in [(own, true), (Path::new("ui"), false)] {
                let Some(target) = resolved(base, &written) else {
                    continue;
                };
                let real = root.join(&target);
                if !target.starts_with("ui") && (real.is_file() || folders_count && real.is_dir()) {
                    found.insert(target.to_string_lossy().into_owned());
                }
            }
        }
    }
}

/// The path below the repository that `written` names from `base`, if it stays inside.
fn resolved(base: &Path, written: &str) -> Option<PathBuf> {
    let mut path = base.to_path_buf();
    for part in Path::new(written).components() {
        match part {
            Component::ParentDir => path.pop().then_some(())?,
            part => path.push(part),
        }
    }
    Some(path)
}

/// The checkout used by Cargo or by a remapped nextest archive.
fn checkout() -> PathBuf {
    std::env::current_dir()
        .unwrap()
        .ancestors()
        .find(|folder| folder.join("rust/Cargo.toml").is_file())
        .expect("CI selector test checkout")
        .to_path_buf()
}

#[test]
fn ci_select_ui_runs_for_every_file_that_ui_reads_outside_itself() {
    let root = checkout();
    let mut found = BTreeSet::new();
    leading_out(&root, &root.join("ui"), &mut found);
    assert!(!found.is_empty(), "the search of ui/ found no path at all");
    let missing: Vec<_> = found
        .iter()
        .filter(|path| !selection::UI_FILES.contains(&path.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "add to UI_FILES in selection.rs: {missing:?}"
    );
    for path in selection::UI_FILES {
        assert!(root.join(path).is_file(), "UI_FILES names no file: {path}");
        assert!(select(&[path])[UI], "{path}");
    }
}

#[test]
fn ci_select_ui_search_follows_urls_imports_and_the_working_folder() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (path, text) in [
        ("tools/list.txt", ""),
        ("data/schema.json", ""),
        ("vendor/lib.js", ""),
        ("ui/own.ts", ""),
        (
            "ui/src/model/a.test.ts",
            r#"new URL("../../../tools/list.txt", import.meta.url); import("../../own")
               readFileSync('../data/schema.json'); join(x, "..", "y"); const up = "../nothing""#,
        ),
        (
            "ui/vite.config.ts",
            "alias: `../vendor/lib.js`, other: `../${name}.json`",
        ),
        ("ui/README.md", r#"see "../tools/list.txt""#),
        ("ui/node_modules/x/index.js", r#"require("../../../data")"#),
    ] {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let mut found = BTreeSet::new();
    leading_out(root, &root.join("ui"), &mut found);
    let expected = [
        "../${name}.json",
        "data/schema.json",
        "tools/list.txt",
        "vendor/lib.js",
    ];
    assert_eq!(found, expected.map(str::to_owned).into());
}

/// The interface's place in a selection; the last place says "full".
const UI: usize = 6;

/// The selection of these changed paths.
fn select(paths: &[&str]) -> [bool; 8] {
    let paths: Vec<_> = paths.iter().map(|path| (*path).to_owned()).collect();
    selection::select(&paths)
}

#[test]
fn ci_select_ui_runs_for_the_interface_and_for_its_own_job() {
    for path in [
        "ui/src/App.tsx",
        "ui/tests/shell.spec.ts",
        "ui/package-lock.json",
        "ui/README.md",
        ".github/workflows/tests.yml",
        "rust/plangraph-cli/src/live_page/web_jail.rs",
        "rust/plangraph-cli/src/live_page/web_ui_check.rs",
        ".github/actions/bounded-step/action.yml",
        "unknown.file",
    ] {
        assert!(select(&[path])[UI], "{path}");
        assert!(select(&["docs/change.md", path])[UI], "{path}");
    }
    assert!(select(&[])[UI]);
}

#[test]
fn ci_select_ui_does_not_run_for_other_code_or_documents() {
    for path in [
        "rust/plangraph-cli/src/lib.rs",
        "docs/change.md",
        "src/plangraph/web/app.js",
        "tests/test_render.py",
        "skills/review/SKILL.md",
        ".github/workflows/ci-queue-support.yml",
    ] {
        assert!(!select(&[path])[UI], "{path}");
    }
}

#[test]
fn ci_select_ui_change_selects_no_other_suite_and_no_local_run() {
    let only = [false, false, false, false, false, false, true, false];
    assert_eq!(select(&["ui/src/App.tsx"]), only);
    let paths = ["ui/src/App.tsx".to_owned()];
    assert!(!selection::budget(Some(&paths), only)[UI]);
    assert!(!selection::budget(None, [true; 8])[UI]);
}

/// The browser save proof must reach the existing required UI job from all its callers.
#[test]
fn ci_select_ui_reaches_the_real_save_path_and_rejects_a_failed_proof() {
    for path in [
        "ui/src/data/send.ts",
        "rust/plangraph-cli/src/owner_web/requests.rs",
        "src/plangraph/keeper/store_answer.py",
        "src/plangraph/keeper/store_messages.py",
        "rust/plangraph-cli/tests/owner_web/kept.rs",
        "rust/plangraph-cli/tests/owner_web.rs",
        "rust/worker-core/src/test_postgres.rs",
        "rust/test_support/keeper_postgres.rs",
        "rust/test_support/python.rs",
        "rust/test_support/cargo_manifest.rs",
        "tools/pgtest.py",
        "src/plangraph/fleet_bus/contract.py",
        "src/plangraph/inbox/routes.py",
        "src/plangraph/__init__.py",
        "src/plangraph/_loaded_identity.py",
        "src/plangraph/views.py",
        "src/plangraph/views_graph.py",
        "deploy/keeper-proxy/nginx.conf",
        "rust/pg-page-check/src/next.rs",
    ] {
        assert!(select(&[path])[UI], "{path}");
    }
    let [.., selected, full] = select(&["rust/test_support/python.rs"]);
    assert_eq!(
        gate::problems(
            &needs(full, selected, Some("failure")),
            full,
            "pull_request"
        ),
        ["ui: failure"]
    );
}

/// Every job green, with the interface selected or not and its job ending as given.
fn needs(full: bool, selected: bool, result: Option<&str>) -> Value {
    let mut outputs = json!({"full": full.to_string()});
    for suite in selection::SUITES {
        outputs[suite] = json!(full.to_string());
    }
    outputs["ui"] = json!(selected.to_string());
    let mut needs = json!({"select": {"result": "success", "outputs": outputs}});
    for job in gate::ALWAYS
        .into_iter()
        .chain(selection::SUITES)
        .chain(["rust-test", "postgres-fixtures"])
    {
        needs[job] = json!({"result": "success"});
    }
    match result {
        Some(result) => needs["ui"]["result"] = json!(result),
        None => {
            needs.as_object_mut().unwrap().remove("ui");
        }
    }
    needs
}

#[test]
fn ci_select_gate_requires_the_ui_job_exactly_when_it_is_selected() {
    for full in [false, true] {
        for result in [Some("failure"), Some("cancelled"), Some("skipped"), None] {
            let red = format!("ui: {}", result.unwrap_or("missing"));
            assert_eq!(
                gate::problems(&needs(full, true, result), full, "merge_group"),
                [red],
                "{full} {result:?}"
            );
            // A merge group is full and may still not reach the interface.
            assert!(
                gate::problems(&needs(full, false, result), full, "merge_group").is_empty(),
                "{full} {result:?}"
            );
        }
        for selected in [false, true] {
            let green = needs(full, selected, Some("success"));
            assert!(
                gate::problems(&green, full, "merge_group").is_empty(),
                "{full} {selected}"
            );
        }
    }
}

#[test]
fn ci_select_gate_requires_the_ui_job_when_the_selection_says_nothing_of_it() {
    let mut silent = needs(false, false, Some("skipped"));
    silent["select"]["outputs"]
        .as_object_mut()
        .unwrap()
        .remove("ui");
    assert_eq!(
        gate::problems(&silent, false, "merge_group"),
        ["ui: skipped"]
    );
}

#[test]
fn ci_select_gate_lets_only_a_full_merge_group_leave_out_the_interface() {
    let narrowed = needs(true, false, Some("skipped"));
    assert!(gate::problems(&narrowed, true, "merge_group").is_empty());
    for event in ["pull_request", "schedule", "workflow_dispatch"] {
        for require_full in [false, true] {
            assert_eq!(
                gate::problems(&narrowed, require_full, event),
                ["ui: skipped"],
                "{event} {require_full}"
            );
        }
    }
}
