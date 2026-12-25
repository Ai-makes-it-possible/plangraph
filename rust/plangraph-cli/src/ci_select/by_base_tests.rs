use std::collections::BTreeMap;
use std::path::Path;

use regex::Regex;

use super::{complete, union, KEYS, NOTES, SOURCES};

fn fields(report: &str) -> BTreeMap<&str, &str> {
    report
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect()
}

#[test]
fn a_suite_either_program_selects_runs() {
    let base = "pytest=true\nrust=false\nrust-worker=true\nfull=false\nbase=abc\n";
    let candidate = "pytest=false\nrust=true\nrust-worker=false\nfull=false\nnew-suite=true\n";
    for (one, other) in [(base, candidate), (candidate, base)] {
        let both = union(one, other);
        let both = fields(&both);
        for suite in ["pytest", "rust", "rust-worker", "new-suite"] {
            assert_eq!(both[suite], "true", "{suite}");
        }
        assert_eq!(both["full"], "false");
        assert_eq!(both["base"], "abc");
    }
}

#[test]
fn a_run_stays_narrowed_only_when_both_narrow_it() {
    let narrow = "rust=true\naffected=true\nrust-packages=b a\n";
    let other = "rust=true\naffected=true\nrust-packages=c a\n";
    let both = union(narrow, other);
    assert_eq!(fields(&both)["affected"], "true");
    assert_eq!(fields(&both)["rust-packages"], "a b c");
    // A blank list is no list: the whole workspace.
    for wide in [
        "rust=true\n",
        "rust=true\nfull=true\n",
        "rust=true\nrust-packages= \t\n",
    ] {
        for (one, other) in [(narrow, wide), (wide, narrow)] {
            let both = union(one, other);
            assert!(!fields(&both).contains_key("affected"), "{both}");
            assert!(!fields(&both).contains_key("rust-packages"), "{both}");
        }
    }
    // A report without Rust says nothing about the packages.
    let both = union(narrow, "rust=false\naffected=true\n");
    assert_eq!(fields(&both)["rust-packages"], "b a");
}

#[test]
fn a_reason_to_skip_needs_both_programs() {
    let proof = "pytest=false\ntested=true\nevidence=merge-group run 4 attempt 1\n";
    let duplicate = "pytest=false\nduplicate=success\n";
    for reason in [proof, duplicate] {
        for (one, other) in [(reason, "pytest=true\n"), ("pytest=true\n", reason)] {
            let both = union(one, other);
            assert_eq!(
                fields(&both),
                BTreeMap::from([("pytest", "true")]),
                "{both}"
            );
        }
        assert_eq!(fields(&union(reason, reason)), fields(reason));
    }
    // One program read the earlier run as failed: ci-gate sees the failure.
    let failed = "pytest=false\nduplicate=failure\n";
    for (one, other) in [
        (duplicate, failed),
        (failed, duplicate),
        (proof, failed),
        (failed, proof),
    ] {
        assert_eq!(fields(&union(one, other)), fields(failed));
    }
    // Two different reasons: the base program's stands alone.
    assert_eq!(fields(&union(proof, duplicate)), fields(proof));
}

#[test]
fn the_tree_guard_mode_is_the_one_the_base_gate_computes() {
    for (base, candidate, expected) in [
        ("required", "text-only", "required"),
        ("off", "required", "off"),
        ("text-only", "off", "text-only"),
    ] {
        let both = union(
            &format!("tree-guard-mode={base}\n"),
            &format!("tree-guard-mode={candidate}\n"),
        );
        assert_eq!(fields(&both)["tree-guard-mode"], expected);
    }
}

/// The base's answer stands alone only when nothing can be added to it.
#[test]
fn only_a_full_answer_of_known_suites_is_complete() {
    let full: String = KEYS.iter().map(|key| format!("{key}=true\n")).collect();
    let full = format!("{full}tree-guard-mode=required\nbase=abc\n");
    let workflow: String = KEYS
        .iter()
        .chain(&NOTES)
        .map(|name| format!("{name}: ${{{{ steps.sel.outputs.{name} }}}}\n"))
        .collect();
    assert!(complete(&full, &workflow));
    assert!(complete(&format!("{full}rust-packages= \n"), &workflow));
    for key in KEYS {
        for other in [format!("{key}=false\n"), String::new()] {
            let less = full.replace(&format!("{key}=true\n"), &other);
            assert!(!complete(&less, &workflow), "{key} {other:?}");
        }
    }
    for narrow in [
        "affected=true",
        "tested=true",
        "evidence=run 4",
        "duplicate=success",
        "rust-packages=owner",
    ] {
        assert!(
            !complete(&format!("{full}{narrow}\n"), &workflow),
            "{narrow}"
        );
    }
    // A suite only the pull request's workflow knows, or a workflow that cannot be read.
    let newer = format!("{workflow}new: ${{{{ steps.sel.outputs.new-suite }}}}\n");
    assert!(!complete(&full, &newer));
    assert!(!complete(&full, ""));
}

fn listed(path: &str) -> bool {
    SOURCES.iter().any(|prefix| path.starts_with(prefix))
}

/// Every module the selector's and the runner placement's files name is on the list.
#[test]
fn the_source_list_covers_what_the_selector_is_built_from() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for prefix in SOURCES {
        let path = root.join(prefix);
        let parent = path.parent().unwrap();
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(
            path.is_dir()
                || std::fs::read_dir(parent).unwrap().any(|entry| entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(name)),
            "{prefix} names nothing"
        );
    }
    // The GitHub reads of the runner placement's adapter live in their own crate.
    assert!(listed("rust/pg-github-read/src/lib.rs"));
    let used = Regex::new(r"\b(crate|pg_worker_core)::(\{[^}]*\}|\w+(?:::\w+)?)").unwrap();
    for file in [
        "ci_select/args",
        "ci_select/command",
        "ci_select/dispatch",
        "ci_select/evidence",
        "ci_select/guards",
        "ci_select/inputs",
        "ci_select/merge_only",
        "ci_select/selection",
        "runner/queue",
        "runner/queue/hand_out",
        "runner/queue/origin",
        "runner/queue/refresh",
    ] {
        let file = format!("rust/plangraph-cli/src/{file}.rs");
        assert!(listed(&file), "{file}");
        let text = std::fs::read_to_string(root.join(&file)).unwrap();
        for found in used.captures_iter(&text) {
            let sources = match &found[1] {
                "crate" => "rust/plangraph-cli/src",
                _ => "rust/worker-core/src",
            };
            for item in found[2].trim_matches(['{', '}']).split(',') {
                let mut parts = item.trim().split("::");
                let module = parts.next().unwrap();
                if module.is_empty() || module == "ci_select" {
                    continue;
                }
                let inner = parts.next().map(|part| format!("{module}/{part}.rs"));
                let path = inner
                    .filter(|path| root.join(sources).join(path).is_file())
                    .unwrap_or_else(|| format!("{module}.rs"));
                assert!(listed(&format!("{sources}/{path}")), "{file}: {path}");
            }
        }
    }
}
