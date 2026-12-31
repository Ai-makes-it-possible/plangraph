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
