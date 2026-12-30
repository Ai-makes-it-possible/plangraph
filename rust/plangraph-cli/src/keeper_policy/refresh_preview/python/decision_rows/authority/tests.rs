use super::{append_header, router_authorship, router_effect, Row};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;

/// Reserve every waiver spelling recognized by the live decision reader.
#[test]
fn router_effect_reserves_reader_waiver_spellings() {
    let Some(py) = interpreter_for(
        module_path!(),
        "router_effect_reserves_reader_waiver_spellings",
    ) else {
        return;
    };
    let adapter = py.module("plangraph.keeper.evidence_decisions").unwrap();
    for text in [
        "Waives: demo:ITEM",
        "Waıves: demo:ITEM",
        "WAİVES: demo:ITEM",
    ] {
        assert_eq!(
            router_effect(&py, &adapter, [text, "fixture-holder", ""]).unwrap(),
            Some("Waives:"),
            "{text}"
        );
    }
    assert_eq!(
        router_effect(&py, &adapter, ["A local decision.", "fixture-holder", ""]).unwrap(),
        None
    );
}

/// Router aliases require an ASCII digit immediately after the case-insensitive prefix.
#[test]
fn router_authorship_includes_numbered_aliases() {
    for (author, expected) in [
        ("old-routeR-slot", true),
        ("routing-7", true),
        ("x routING-12 y", true),
        ("routing", false),
        ("routing-", false),
        ("routing-x", false),
        ("rerouting plan", false),
        ("routing-١", false),
    ] {
        assert_eq!(router_authorship(author), expected, "{author:?}");
    }
}

/// The only data row shape admitted stays a single row of the exported table.
#[test]
fn appended_cells_cannot_control_the_exported_table() {
    let mut row = Row {
        project: "demo".into(),
        by: "holder".into(),
        text: "ordinary decision".into(),
        why: String::new(),
        kind: "decision".into(),
    };
    assert_eq!(row.validate(), Ok(()));
    for text in [
        "decision",
        "  DeCiSiOn  ",
        ":---:",
        "text | by",
        "text\nwhy",
        "text\u{2028}why",
    ] {
        row.text = text.into();
        assert!(row.validate().is_err(), "{text:?}");
    }
    row.text = "ordinary decision".into();
    row.why = "---".into();
    assert!(row.validate().is_err());
    row.why = "explanation".into();
    row.by = "word\u{85}column".into();
    assert!(row.validate().is_err());
}

/// A positional write cannot satisfy an imported header that puts By or Date in a different cell.
#[test]
fn the_append_header_keeps_authority_in_the_author_column() {
    assert!(append_header("| Id | Project | Decision | By | Why |"));
    assert!(append_header("| Id | Project | Decision |"));
    assert!(!append_header("| Id | Project | Decision | Why | By |"));
    assert!(!append_header("| Id | Project | Decision | By | Date |"));
}

/// A visible strict table still cannot receive a row if the frozen parser hides it.
#[test]
fn append_boundary_must_exist_in_both_decision_views() {
    use super::store::append_table_headers;
    use crate::decision_ledger::DecisionLog;
    let table = "| Id | Project | Decision | By | Why |\n|---|---|---|---|---|\n";
    let valid = DecisionLog::parse(table).unwrap();
    assert!(append_table_headers(&valid)
        .unwrap()
        .into_iter()
        .all(append_header));
    let hidden = format!("```inline```\u{2028}preface\n{table}");
    let hidden = DecisionLog::parse(&hidden).unwrap();
    assert!(append_table_headers(&hidden).is_none());
    let stale_separator = format!(
        "Preface\u{2028}{}\u{2028}|---|---|---|---|---|\u{2028}```inline```\n{table}",
        table.lines().next().unwrap()
    );
    let stale_separator = DecisionLog::parse(&stale_separator).unwrap();
    assert!(append_table_headers(&stale_separator).is_none());
}

/// The append path refuses a broken source before reading receipts or allocating a second GO.
#[test]
fn keeper_append_duplicate_guard_refuses_unclosed_fences_without_writing() {
    let Some(py) = interpreter_for(
        module_path!(),
        "keeper_append_duplicate_guard_refuses_unclosed_fences_without_writing",
    ) else {
        return;
    };
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let text = format!(
        "GO #9 GO-HEAD {} merged as {} (CI 1 green) GO-KEYS [demo:ITEM] router.",
        "a".repeat(40),
        "b".repeat(40)
    );
    let existing = crate::land::finish_row::table_row(10, "demo", &format!("{text} | router |"));
    for (line, log) in crate::decision_ledger::open_fence_positions(&existing) {
        let cursor = mock.call(&[], &[]).unwrap();
        let execute = mock.call(&[], &[("return_value", &cursor)]).unwrap();
        let conn = py
            .module("types")
            .unwrap()
            .attr("SimpleNamespace")
            .unwrap()
            .call(&[], &[("execute", &execute)])
            .unwrap();
        let values = [
            [serde_json::json!({"import_id":1,"seq":0}).to_string()],
            [serde_json::json!([log, 0]).to_string()],
            ["null".into()],
            ["11".into()],
            ["10".into()],
            ["1".into()],
        ];
        cursor
            .attr("fetchone")
            .unwrap()
            .set("side_effect", &py.json(&values).unwrap())
            .unwrap();
        let row = Row {
            project: "demo".into(),
            by: "router".into(),
            text: text.clone(),
            why: String::new(),
            kind: "go".into(),
        };
        assert!(super::append(&py, &conn, row, "router", true, &[])
            .unwrap()
            .is_none());
        assert_eq!(
            py.exception_summary().unwrap(),
            format!("unavailable: unclosed code fence in decision log at line {line}")
        );
        let calls: usize = execute.attr("call_count").unwrap().decode_json().unwrap();
        assert_eq!(calls, 2, "append got past reading the document: {log}");
    }
}
