use super::affected_fit::{plan_fits, widen, AFFECTED_PROGRAM_LIMIT};
use crate::fast_checks::unit_programs;
use std::path::Path;

#[test]
fn a_unit_step_counts_the_library_and_each_binary() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(unit_programs(dir.path()), 0);
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("bin/tool")).unwrap();
    for file in [
        "lib.rs",
        "main.rs",
        "bin/one.rs",
        "bin/tool/main.rs",
        "bin/notes.txt",
    ] {
        std::fs::write(src.join(file), "").unwrap();
    }
    assert_eq!(unit_programs(dir.path()), 4);
}

#[test]
fn a_plan_over_the_limit_or_unreadable_is_not_run_serially() {
    assert!(plan_fits(Ok(0)));
    assert!(plan_fits(Ok(AFFECTED_PROGRAM_LIMIT)));
    assert!(!plan_fits(Ok(AFFECTED_PROGRAM_LIMIT + 1)));
    assert!(!plan_fits(Err("unreadable".into())));
}

#[test]
fn only_a_pull_request_with_a_selected_rust_suite_and_an_unreadable_plan_is_widened() {
    let root = Path::new("/srv/t/no-checkout");
    let paths = vec!["rust/plangraph-cli/src/lib.rs".to_string()];
    let run = |event: &str, key: usize, paths: Option<&[String]>, affected: bool| {
        let mut selected = [false; 8];
        selected[key] = true;
        (
            widen(root, "HEAD", event, paths, &mut selected, affected),
            selected,
        )
    };
    // The worker and spike suites count like the workspace suite.
    for key in [2, 3, 4] {
        let (wide, selected) = run("pull_request", key, Some(&paths), true);
        assert!(wide.is_some() && selected[1] && selected[2] && selected[3] && selected[4]);
    }
    assert!(run("pull_request", 2, None, true).0.is_some());
    assert!(run("push", 2, Some(&paths), true).0.is_none());
    assert!(run("workflow_dispatch", 2, Some(&paths), true).0.is_none());
    assert!(run("pull_request", 0, Some(&paths), true).0.is_none());
    assert!(run("pull_request", 2, Some(&paths), false).0.is_none());
}
