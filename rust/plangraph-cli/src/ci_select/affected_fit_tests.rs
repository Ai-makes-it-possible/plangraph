use super::affected_fit::{keeps_affected, plan_fits, AFFECTED_PROGRAM_LIMIT};
use crate::fast_checks::program_count;
use std::path::Path;

fn command(text: &str) -> Vec<String> {
    text.split_whitespace().map(String::from).collect()
}

#[test]
fn programs_are_the_named_tests_and_one_per_unit_step() {
    let plan = vec![
        command("cargo test -p a --no-fail-fast --test one --test two"),
        command("cargo test -p a --no-fail-fast --lib --bins -- filter"),
        command("cargo build -p a --bin a"),
    ];
    assert_eq!(program_count(&plan), 3);
    assert_eq!(program_count(&[]), 0);
}

#[test]
fn a_plan_over_the_limit_or_unreadable_is_not_run_serially() {
    assert!(plan_fits(Ok(0)));
    assert!(plan_fits(Ok(AFFECTED_PROGRAM_LIMIT)));
    assert!(!plan_fits(Ok(AFFECTED_PROGRAM_LIMIT + 1)));
    assert!(!plan_fits(Err("unreadable".into())));
}

#[test]
fn affected_is_cleared_only_for_a_rust_run_whose_plan_cannot_be_counted() {
    let root = Path::new("/srv/t/no-checkout");
    let paths = vec!["rust/plangraph-cli/src/lib.rs".to_string()];
    let mut rust = [false; 8];
    rust[2] = true;
    assert!(!keeps_affected(root, Some(&paths), rust, true));
    assert!(!keeps_affected(root, None, rust, true));
    assert!(keeps_affected(root, Some(&paths), [false; 8], true));
    assert!(!keeps_affected(root, Some(&paths), rust, false));
}
