use super::*;

fn answer(tip: &str, state: State) -> Answer {
    Answer {
        tip: tip.into(),
        state,
        runs: Vec::new(),
        bound_t: 0,
        at: 0,
    }
}

#[test]
fn an_answer_is_reused_for_the_same_tip_while_it_is_young() {
    let dir = tempfile::tempdir().unwrap();
    save(dir.path(), "o/r", "main", &answer("aa", State::Green), 100);
    assert!(reuse(dir.path(), "o/r", "main", "aa", 100 + SHARE_SECS - 1).is_some());
    assert!(reuse(dir.path(), "o/r", "main", "aa", 100 + SHARE_SECS).is_none());
    assert!(reuse(dir.path(), "o/r", "main", "bb", 101).is_none());
    assert!(reuse(dir.path(), "o/other", "main", "aa", 101).is_none());
    assert!(reuse(dir.path(), "o/r", "main", "aa", 99).is_none());
}

#[test]
fn an_unreadable_state_is_never_stored() {
    let dir = tempfile::tempdir().unwrap();
    let unknown = State::StateUnknown {
        failing_read: "x".into(),
    };
    save(dir.path(), "o/r", "main", &answer("aa", unknown), 100);
    assert!(reuse(dir.path(), "o/r", "main", "aa", 101).is_none());
}

#[test]
fn a_red_state_is_shared_like_any_other() {
    let dir = tempfile::tempdir().unwrap();
    let red = State::Red {
        blocking: Vec::new(),
    };
    save(dir.path(), "o/r", "main", &answer("aa", red.clone()), 100);
    assert_eq!(
        reuse(dir.path(), "o/r", "main", "aa", 110).unwrap().state,
        red
    );
}

fn with_run(id: u64, number: u32, status: &str) -> Answer {
    use super::super::main_state::{Attempt, Run};
    let mut stored = answer("aa", State::Green);
    stored.runs.push(Run {
        id,
        event: "push".into(),
        attempts: vec![Attempt {
            number,
            status: status.into(),
            conclusion: None,
            started: 0,
            concluded: 0,
            completion_times: Vec::new(),
            tier: "full".into(),
            jobs: Vec::new(),
        }],
        refname: "main".into(),
        fast: false,
    });
    stored
}

fn row(id: u64, attempt: u64, status: &str, event: &str) -> Value {
    serde_json::json!({"id": id, "run_attempt": attempt, "status": status, "event": event, "head_sha": "aa"})
}

#[test]
fn a_rerun_or_a_new_run_makes_the_stored_answer_stale() {
    let stored = with_run(7, 1, "completed");
    assert!(still_current(&stored, &[row(7, 1, "completed", "push")]));
    assert!(!still_current(&stored, &[row(7, 2, "in_progress", "push")]));
    assert!(!still_current(&stored, &[row(7, 1, "in_progress", "push")]));
    assert!(!still_current(&stored, &[]));
    let new_push = [row(7, 1, "completed", "push"), row(8, 1, "queued", "push")];
    assert!(!still_current(&stored, &new_push));
    let pr = [
        row(7, 1, "completed", "push"),
        row(9, 1, "queued", "pull_request"),
    ];
    assert!(still_current(&stored, &pr));
}
