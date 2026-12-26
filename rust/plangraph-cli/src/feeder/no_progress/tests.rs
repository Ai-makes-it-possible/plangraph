use super::*;

/// A project may have a ready item without its writer having made progress yet.
fn ready(name: &str) -> Reading {
    Reading {
        project: name.into(),
        paused: false,
        ready: Some(true),
        writer: false,
        last_commit: None,
        last_close: None,
        cause: Cause::ModelUsedUp,
    }
}

/// One alarm opens at 60 minutes and stays one alarm while the standstill continues.
#[test]
fn project_standstill_alarms_once_at_sixty_minutes_with_its_cause() {
    let mut state = State::default();
    let samples = [ready("sample-project"), ready("other-project")];
    assert!(state.observe(100, &samples).is_empty());
    assert!(state.observe(3700 - 1, &samples).is_empty());
    let first = state.observe(3700, &samples);
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].cause, Cause::ModelUsedUp);
    assert_eq!(state.observe(3800, &samples), first);
}

/// The owner pause removes a finding and does not accrue idle time.
#[test]
fn project_standstill_never_alarms_for_paused_projects() {
    let mut state = State::default();
    let mut sample = ready("sample-project");
    state.observe(100, std::slice::from_ref(&sample));
    sample.paused = true;
    assert!(state
        .observe(3700, std::slice::from_ref(&sample))
        .is_empty());
    sample.paused = false;
    assert!(state.observe(3800, &[sample]).is_empty());
}

/// A project absent from an authoritative inventory starts a new idle span on return.
#[test]
fn project_standstill_restarts_when_a_project_returns() {
    let mut state = State::default();
    let sample = ready("sample-project");
    let other = ready("other-project");
    let both = [sample, other.clone()];
    assert!(state.observe(100, &both).is_empty());
    assert_eq!(state.observe(3700, &both).len(), 2);
    let remaining = state.observe(3800, &[other]);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].project, "other-project");
    assert_eq!(state.observe(3900, &both), remaining);
    assert_eq!(state.observe(7499, &both), remaining);
    let alarms = state.observe(7500, &both);
    assert_eq!(alarms.len(), 2);
    assert_eq!(alarms[1].project, "sample-project");
    assert_eq!(alarms[1].since, 3900);
}

/// Any one of the three progress signals closes the alarm on the very next read.
#[test]
fn project_standstill_ends_on_commit_writer_or_closed_item() {
    for progress in [
        |row: &mut Reading| row.last_commit = Some(3800),
        |row: &mut Reading| row.writer = true,
        |row: &mut Reading| row.last_close = Some(3800),
    ] {
        let mut state = State::default();
        let mut sample = ready("sample-project");
        state.observe(100, std::slice::from_ref(&sample));
        assert_eq!(state.observe(3700, std::slice::from_ref(&sample)).len(), 1);
        progress(&mut sample);
        assert!(state
            .observe(3800, std::slice::from_ref(&sample))
            .is_empty());
        assert!(state.observe(3801, &[sample]).is_empty());
    }
}

/// An unread sample cannot create an alarm or erase one. Known progress still ends it.
#[test]
fn project_standstill_survives_unread_sources_until_progress() {
    let mut state = State::default();
    let mut sample = ready("sample-project");
    state.observe(100, std::slice::from_ref(&sample));
    sample.ready = None;
    assert!(state
        .observe(3700, std::slice::from_ref(&sample))
        .is_empty());
    sample.ready = Some(true);
    assert_eq!(state.observe(3800, std::slice::from_ref(&sample)).len(), 1);
    sample.ready = None;
    assert_eq!(state.observe(3801, std::slice::from_ref(&sample)).len(), 1);
    sample.last_close = Some(3802);
    assert!(state.observe(3802, &[sample]).is_empty());
}
