//! Command-level checks for unexpected Rust unwinds.

use super::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

thread_local! {
    static FORCED_UNWIND: Cell<Option<(UnwindSite, &'static str)>> = const { Cell::new(None) };
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::ci_select::merge_gate) enum UnwindSite {
    Policy,
    Decision,
    Parse,
    Coverage,
    Render,
}

const UNWIND_CASES: &[(&str, UnwindSite, &str)] = &[
    ("parser-runtime", UnwindSite::Parse, "RuntimeError"),
    ("coverage-runtime", UnwindSite::Coverage, "RuntimeError"),
    ("parser-type", UnwindSite::Parse, "TypeError"),
    ("coverage-type", UnwindSite::Coverage, "TypeError"),
    ("parser-recursion", UnwindSite::Parse, "RecursionError"),
    ("coverage-recursion", UnwindSite::Coverage, "RecursionError"),
    ("whole-decision", UnwindSite::Decision, "RuntimeError"),
    ("policy-provider", UnwindSite::Policy, "RuntimeError"),
    ("render-go", UnwindSite::Render, "GO rendering"),
    ("render-refusal", UnwindSite::Render, "refusal rendering"),
];

/// Simulate one unexpected unwind at the selected command boundary.
pub(in crate::ci_select::merge_gate) fn unwind_at(site: UnwindSite) {
    if let Some((_, kind)) = FORCED_UNWIND
        .get()
        .filter(|(expected, _)| *expected == site)
    {
        panic!("private {kind} fixture detail");
    }
}

/// Inject parser unwinds through the same callback as production.
pub(in crate::ci_select::merge_gate) fn parse_verdict(text: &str) -> Option<offline_seat::Verdict> {
    unwind_at(UnwindSite::Parse);
    offline_seat::parse_verdict(text)
}

/// Configure a specific dependency unwind in the isolated CLI child.
pub(super) fn configure(case: &str) -> bool {
    let Some(&(_, site, kind)) = UNWIND_CASES.iter().find(|(name, _, _)| *name == case) else {
        return false;
    };
    FORCED_UNWIND.set(Some((site, kind)));
    if site == UnwindSite::Coverage {
        COVERAGE_OVERRIDE.set(Some(|writers, seats, need, sensitive| {
            unwind_at(UnwindSite::Coverage);
            offline_seat::coverage(writers, seats, need, sensitive)
        }));
    }
    true
}

/// Each dependency unwind produces the exact legacy refusal through the CLI.
#[test]
fn offline_gate_rust_unwinds_cannot_publish_go() {
    let dir = tempfile::tempdir().unwrap();
    for &(case, _, _) in UNWIND_CASES {
        let mut facts = evidence();
        if case == "render-refusal" {
            facts["preflight_present"] = json!(false);
        }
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

/// Other threads and later panics still use the caller's existing panic hook.
#[test]
fn offline_gate_panic_hook_is_scoped() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("facts.json"), evidence().to_string()).unwrap();
    let output = child(
        dir.path(),
        "ci_select::merge_gate::tests::unwinds::offline_panic_hook_scope_child",
        "OFFLINE_GATE_HOOK_SCOPE",
        "1",
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// Install a sentinel hook only in the isolated test process.
#[test]
fn offline_panic_hook_scope_child() {
    if std::env::var_os("OFFLINE_GATE_HOOK_SCOPE").is_none() {
        return;
    }
    let forwarded = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&forwarded);
    panic::set_hook(Box::new(move |_| {
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    COVERAGE_OVERRIDE.set(Some(|_, _, _, _| {
        assert!(std::thread::spawn(|| panic!("unrelated thread"))
            .join()
            .is_err());
        panic!("guarded command")
    }));
    assert!(guarded_response(&["facts.json".into()]).is_none());
    assert_eq!(forwarded.load(Ordering::Relaxed), 1);
    assert!(panic::catch_unwind(|| panic!("later panic")).is_err());
    assert_eq!(forwarded.load(Ordering::Relaxed), 2);
}
