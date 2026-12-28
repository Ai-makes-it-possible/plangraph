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
