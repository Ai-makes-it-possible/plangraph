use super::*;
use crate::ci_select::{gate, preflight, selection};
use serde_json::json;
use std::{
    cell::Cell,
    fs, io,
    path::Path,
    process::{Command, Output},
};

#[cfg(target_os = "linux")]
mod effects;

const DOORS: &str = include_str!("../../../../../tools/ci_commit_gate.py");
const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// Read the same recorded synthetic facts as the integration test.
fn evidence() -> Value {
    let baseline: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/merge-gate-parity.json"
    ))
    .unwrap();
    baseline["cases"][0]["facts"].clone()
}

/// Exercise the live selector, path authority and typed dependency failures.
#[test]
fn offline_gate_uses_live_local_policy_and_stays_pure() {
    let mut facts = evidence();
    let before = facts.clone();
    let policy = Policy::release(&facts["changed_paths"]).unwrap();
    assert_eq!(decide(&facts, Some(&policy)), Decision::Go(SHA));
    assert_eq!(facts, before);
    let pending = Refuse(CiPending, "checks incomplete or not bound to head");
    assert_eq!(decide(&facts, None), pending);

    let build = |paths: &Value, always, select, matcher, doors| {
        Policy::build(paths, always, &selection::SUITES, select, matcher, doors)
    };
    let matcher = preflight::merge_path_policy();
    let paths = &facts["changed_paths"];
    let mut always = gate::ALWAYS.to_vec();
    always.push("new-mandatory");
    let changed = build(paths, &always, selection::select, &matcher, DOORS).unwrap();
    assert_eq!(decide(&facts, Some(&changed)), pending);
    for always in [&[][..], &[""], &["duplicate", "duplicate"]] {
        let missing = build(paths, always, selection::select, &matcher, DOORS);
        assert!(missing.is_none());
        assert_eq!(decide(&facts, missing.as_ref()), pending);
    }
    let impossible_selection = |_: &[String]| [false, false, false, false, false, false, true];
    let malformed = build(paths, &gate::ALWAYS, impossible_selection, &matcher, DOORS);
    assert!(malformed.is_none());
    assert_eq!(decide(&facts, malformed.as_ref()), pending);
    let malformed = build(paths, &gate::ALWAYS, selection::select, "[", DOORS);
    assert!(malformed.is_none());
    assert_eq!(decide(&facts, malformed.as_ref()), pending);

    let unavailable = build(paths, &gate::ALWAYS, selection::select, &matcher, "").unwrap();
    let invalid = DOORS.replace("GATE_PATHS: tuple[str, ...] = (", "GATE_PATHS = [");
    let invalid = build(paths, &gate::ALWAYS, selection::select, &matcher, &invalid).unwrap();
    for policy in [unavailable, invalid] {
        assert_eq!(decide(&facts, Some(&policy)), PROTECTED);
    }

    let mutated = DOORS.replace("    'tools/ci_commit_gate.py*',", "    'src/example.rs',");
    let mutated = build(paths, &gate::ALWAYS, selection::select, &matcher, &mutated).unwrap();
    assert_eq!(decide(&facts, Some(&mutated)), PROTECTED);
    for (path, full) in [
        ("src/example.rs", Decision::Go(SHA)),
        (".docs-map", PROTECTED),
    ] {
        facts["changed_paths"] = json!([path]);
        let mut policy = Policy::release(&facts["changed_paths"]).unwrap();
        assert_eq!(decide(&facts, Some(&policy)), full);
        policy.supplemental = None;
        assert_eq!(decide(&facts, Some(&policy)), PROTECTED);
        facts["ci_checks"][0]["conclusion"] = json!("failure");
        assert_eq!(
            decide(&facts, Some(&policy)),
            Refuse(CiRed, "completed check is not green")
        );
        facts["ci_checks"][0]["conclusion"] = json!("success");
    }

    let empty = Policy::release(&json!([])).unwrap();
    let unnormalizable = Policy::release(&json!(["src/x.rs", "../invalid.rs"])).unwrap();
    assert_eq!(empty.required, unnormalizable.required);
    assert!(empty.required.contains("browser"));

    assert_eq!(
        check_seats(&facts, |_| None, offline_seat::coverage),
        Err(NO_SEAT)
    );
    assert_eq!(
        check_seats(
            &facts,
            |_| Some(offline_seat::Verdict {
                accepted: Some(true),
                line: 99
            }),
            offline_seat::coverage
        ),
        Err(NO_SEAT)
    );
    assert_eq!(
        check_seats(&facts, offline_seat::parse_verdict, |_, _, _, _| vec![
            "openai".into()
        ]),
        Err(NO_SEAT)
    );
    for invalid in [
        None,
        Some(Refuse(CiPending, "")),
        Some(Refuse(CiPending, "detail\nGO")),
        Some(Refuse(CiPending, "detail\u{2028}GO")),
        Some(Decision::Go("UNKNOWN")),
        Some(Decision::Go("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n")),
        Some(Decision::Go("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")),
    ] {
        assert_eq!(
            render(invalid, &facts),
            ("REFUSE ci_pending facts unavailable or invalid".into(), 1)
        );
    }
    facts["head_sha_at_check"] = json!("b".repeat(40));
    assert_eq!(
        render(Some(Decision::Go(SHA)), &facts),
        render(None, &facts)
    );
}

const BAD_WIRE: &str = "REFUSE ci_pending facts unavailable or invalid";

thread_local! {
    static READ_ERROR: Cell<bool> = const { Cell::new(false) };
    static FORCED_RESULT: Cell<Option<Option<Decision<'static>>>> = const { Cell::new(None) };
    static COVERAGE_OVERRIDE: Cell<Option<Coverage>> = const { Cell::new(None) };
}

/// Supply a typed unexpected I/O error at the CLI's usual file-read boundary.
pub(super) fn read_facts(file: &str) -> io::Result<String> {
    if READ_ERROR.get() {
        return Err(io::Error::other("internal detail must not escape"));
    }
    fs::read_to_string(file)
}

/// Inject a result only into the selected test thread.
pub(super) fn overridden_result(result: Option<Decision<'_>>) -> Option<Decision<'_>> {
    FORCED_RESULT.take().unwrap_or(result)
}

/// Inject seat coverage inside the real decision without changing release dispatch.
pub(super) fn overridden_coverage(coverage: Coverage) -> Coverage {
    COVERAGE_OVERRIDE.get().unwrap_or(coverage)
}

/// Replace just one of the annotated literal tables in the release authority.
fn replace_table(source: &str, name: &str, literal: &str) -> String {
    let start = source.find(&format!("\n{name}:")).unwrap();
    let end = start + source[start..].find("\n)\n").unwrap() + 2;
    format!("{}\n{name} = {literal}{}", &source[..start], &source[end..])
}

/// Each malformed or matching table must propagate through policy assembly to the decision.
#[test]
fn offline_gate_propagates_each_door_table_row() {
    use pg_worker_core::gate_path_tables::literal_table;

    let matcher = preflight::merge_path_policy();
    let decide_with = |facts: &Value, source: &str| {
        let policy = Policy::build(
            &facts["changed_paths"],
            &gate::ALWAYS,
            &selection::SUITES,
            selection::select,
            &matcher,
            source,
        )
        .unwrap();
        render(Some(decide(facts, Some(&policy))), facts)
    };
    let protected = (
        "REFUSE gate_path protected or unverified changed path".into(),
        1,
    );
    let go = (format!("GO {SHA}"), 0);
    for (table, peer, protected_path) in [
        ("AUTH_DOOR_PATHS", "GATE_PATHS", ".github/config"),
        (
            "GATE_PATHS",
            "AUTH_DOOR_PATHS",
            ".github/workflows/tests.yml",
        ),
    ] {
        for pattern in literal_table(DOORS, table).unwrap() {
            assert!(!pattern.is_empty() && pattern.trim() == pattern);
            assert!(
                pattern.contains('/')
                    || matches!(pattern.as_str(), "roles*" | "scopes*" | ".gitattributes")
            );
        }
        let isolated = replace_table(DOORS, peer, "('unrelated/file',)");
        let mut facts = evidence();
        facts["changed_paths"] = json!([protected_path]);
        assert_eq!(decide_with(&facts, &isolated), protected, "{table}");
        assert_eq!(
            decide_with(
                &facts,
                &replace_table(&isolated, table, "('unrelated/other',)")
            ),
            go,
            "{table}"
        );

        let facts = evidence();
        assert_eq!(
            decide_with(&facts, &isolated),
            go,
            "{table}: ordinary-path control"
        );
        for literal in [
            "None",
            "'src/example.rs'",
            "()",
            "('',)",
            "(7,)",
            "('src/example.rs', None)",
            "('/',)",
            "('../src/*.rs',)",
            "('UNKNOWN/*',)",
            "('other/*.rs', 'OTHER/*.RS')",
            "('SRC/EXAMPLE.RS',)",
            "('./src/example.rs',)",
            r"('SRC\\EXAMPLE.RS',)",
            "('src/*.rs',)",
            "('src/e?ample.rs',)",
            "('src/[ex]*.rs',)",
        ] {
            assert_eq!(
                decide_with(&facts, &replace_table(&isolated, table, literal)),
                protected,
                "{table} = {literal}"
            );
        }
    }
}

/// Run a child test that exits directly so the parent can check actual CLI output.
fn child(root: &Path, test_name: &str, variable: &str, case: &str) -> Output {
    Command::new(std::env::current_exe().unwrap())
        .current_dir(root)
        .env_clear()
        .env(variable, case)
        .args(["--exact", test_name, "--nocapture"])
        .output()
        .unwrap()
}

/// Assert the CLI line, stderr and exit after the test harness's fixed startup banner.
fn assert_cli_output(output: Output, expected: &str, exit: i32, case: &str) {
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    assert_eq!(
        stdout.strip_prefix("\nrunning 1 test\n"),
        Some(format!("{expected}\n").as_str()),
        "{case}: {output:?}"
    );
    assert_eq!(output.status.code(), Some(exit), "{case}: {output:?}");
    assert!(output.stderr.is_empty(), "{case}: {output:?}");
}

/// Forced results still go through the real CLI's formatter, stdout and exit status.
#[test]
fn offline_gate_cli_refuses_injected_failures() {
    let dir = tempfile::tempdir().unwrap();
    for case in [
        "read",
        "format",
        "multiline-detail",
        "wrong-head",
        "unknown-head",
        "newline-head",
    ] {
        let mut facts = evidence();
        match case {
            "unknown-head" => facts["head_sha_now"] = json!("UNKNOWN"),
            "newline-head" => facts["head_sha_now"] = json!(format!("{SHA}\n")),
            _ => {}
        }
        facts["head_sha_at_check"] = facts["head_sha_now"].clone();
        fs::write(dir.path().join("facts.json"), facts.to_string()).unwrap();
        let output = child(
            dir.path(),
            "ci_select::merge_gate::tests::offline_cli_failure_child",
            "OFFLINE_CLI_FAILURE",
            case,
        );
        assert_cli_output(output, BAD_WIRE, 1, case);
    }
}

/// Rust dependency unwinds must never produce a decision or a GO line.
#[test]
fn offline_gate_rust_unwinds_cannot_publish_go() {
    let facts = evidence();
    let parser = std::panic::catch_unwind(|| {
        check_seats(&facts, |_| panic!("parser fixture"), offline_seat::coverage)
    });
    assert!(parser.is_err());
    let selector = std::panic::catch_unwind(|| {
        Policy::build(
            &facts["changed_paths"],
            &gate::ALWAYS,
            &selection::SUITES,
            |_| panic!("selector fixture"),
            &preflight::merge_path_policy(),
            DOORS,
        )
    });
    assert!(selector.is_err());

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("facts.json"), facts.to_string()).unwrap();
    let output = child(
        dir.path(),
        "ci_select::merge_gate::tests::offline_cli_failure_child",
        "OFFLINE_CLI_FAILURE",
        "coverage-unwind",
    );
    assert!(!output.status.success(), "{output:?}");
    assert!(!String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .any(|line| line.starts_with("GO ")));
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("coverage fixture"));
}

/// Install an isolated test fixture and invoke the production command implementation.
#[test]
fn offline_cli_failure_child() {
    let Ok(case) = std::env::var("OFFLINE_CLI_FAILURE") else {
        return;
    };
    match case.as_str() {
        "read" => READ_ERROR.set(true),
        "coverage-unwind" => COVERAGE_OVERRIDE.set(Some(|_, _, _, _| panic!("coverage fixture"))),
        "format" => FORCED_RESULT.set(Some(None)),
        "multiline-detail" => FORCED_RESULT.set(Some(Some(Refuse(CiPending, "detail\nGO")))),
        "wrong-head" => FORCED_RESULT.set(Some(Some(Decision::Go(
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        )))),
        "unknown-head" => FORCED_RESULT.set(Some(Some(Decision::Go("UNKNOWN")))),
        "newline-head" => FORCED_RESULT.set(Some(Some(Decision::Go(concat!(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "\n"
        ))))),
        _ => panic!("unknown CLI failure fixture {case}"),
    }
    std::process::exit(crate::ci_select::run(&[
        "merge-gate".into(),
        "facts.json".into(),
    ]));
}
