//! Which line of the protected log is the decision, and what a failed classification leaves.
use super::row;
use crate::keeper_policy::refresh_preview::{daemon::test_support, python::Python};

fn interpreter(name: &str) -> Option<Python> {
    test_support::interpreter_for(module_path!(), name)
}

/// The rows are those of Keeper's own parser.
#[test]
fn an_example_row_is_no_row_and_a_padded_number_is_the_same_decision() {
    let Some(py) = interpreter("an_example_row_is_no_row_and_a_padded_number_is_the_same_decision")
    else {
        return;
    };
    let real = "| D-0012 | 2026-12-23 | Closes: demo:A | router |";
    let example = "| D-12 | 2026-12-23 | Closes: demo:B | router |";
    let log = format!("```\n{example}\n```\n\n    {example}\n{real}\n");
    assert_eq!(row(&py, &log, "D-12").unwrap(), Ok(real.to_owned()));
    for log in [
        format!("{real}\n{example}\n"),
        format!("```\n{real}\n```\n"),
    ] {
        assert!(row(&py, &log, "D-12").unwrap().is_err(), "{log}");
    }
}

/// A class that cannot be looked up must not replace the error that was being classified.
#[test]
fn a_failed_classification_keeps_the_original_error() {
    let Some(py) = interpreter("a_failed_classification_keeps_the_original_error") else {
        return;
    };
    let number = py.module("builtins").unwrap().attr("int").unwrap();
    let text = py.text("not a number").unwrap();
    for (module, class) in [("no.such.module", "Refused"), ("builtins", "KeyError")] {
        let raised = number.call_preserving_error(&[&text], || Ok(())).unwrap();
        assert!(raised.is_none());
        let taken = py.take_instance(module, class);
        assert!(!matches!(taken, Ok(Some(_))), "{module}");
        assert_eq!(py.exception_summary().unwrap(), "ValueError", "{module}");
    }
}
