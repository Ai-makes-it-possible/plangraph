//! Exercise each decision bridge against the production Python port invocation parser.
#[path = "../src/line_policy/port_invocation.rs"]
mod port_invocation;

use tree_sitter::Parser;

#[test]
fn each_decision_port_line_matches_the_production_invocation_parser() {
    for (source, verb) in [
        (
            include_str!("../../../src/plangraph/keeper/cli_admin.py"),
            "mint-oversight-local",
        ),
        (
            include_str!("../../../src/plangraph/keeper/store_oversight.py"),
            "oversight-store-grant",
        ),
        (
            include_str!("../../../src/plangraph/keeper/store_decision_close.py"),
            "check-claimed-close",
        ),
        (
            include_str!("../../../tools/seat_record.py"),
            "review-seat-order",
        ),
        (
            include_str!("../../../tools/seat_verdict.py"),
            "saved-seat-order",
        ),
        (
            include_str!("../../../tools/seat_verdict.py"),
            "ready-seat-order",
        ),
    ] {
        let line = source
            .lines()
            .find(|line| line.contains(&format!("\"{verb}\"")))
            .expect("implemented Python port handoff")
            .trim();
        let input = if line.ends_with(':') {
            format!("{line} pass")
        } else {
            line.to_owned()
        };
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(&input, None).unwrap();
        assert!(
            port_invocation::validate(tree.root_node(), &input, line, "decision").is_some(),
            "{line}"
        );
    }
}
