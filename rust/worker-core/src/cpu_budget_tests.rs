use super::*;

fn at(secs: u64) -> Clock {
    Clock {
        mono: Duration::from_secs(secs),
        wall: Duration::from_secs(1_000_000 + secs),
    }
}

/// Tick and then apply one sample, as the watcher does.
fn feed(machine: &mut Machine, secs: u64, sample: Result<u64, &str>) -> bool {
    let jumped = machine.tick(at(secs));
    machine.sample(at(secs), &sample.map_err(str::to_owned));
    jumped
}

#[test]
fn starts_present_and_goes_away_only_at_thirty_idle_minutes() {
    let mut machine = Machine::default();
    assert_eq!((machine.state(), machine.cores()), (State::Present, 6));
    feed(&mut machine, 0, Ok(1799));
    assert_eq!(machine.state(), State::Present);
    feed(&mut machine, 5, Ok(1800));
    assert_eq!((machine.state(), machine.cores()), (State::Away, 24));
    feed(&mut machine, 10, Ok(2));
    assert_eq!((machine.state(), machine.cores()), (State::Present, 6));
    assert_eq!((machine.reason(), machine.idle_s()), ("input", Some(2)));
}

#[test]
fn an_invalid_sample_narrows_at_once() {
    let mut machine = Machine::default();
    feed(&mut machine, 0, Ok(4000));
    feed(&mut machine, 5, Err("session_mismatch session=2 console=1"));
    assert_eq!(machine.state(), State::Present);
    assert_eq!(machine.reason(), "session_mismatch session=2 console=1");
    assert_eq!(machine.idle_s(), None);
}

#[test]
fn twenty_seconds_without_a_sample_narrows() {
    let mut machine = Machine::default();
    feed(&mut machine, 0, Ok(4000));
    for secs in 1..20 {
        assert!(!machine.tick(at(secs)));
        assert_eq!(machine.state(), State::Away, "{secs}");
    }
    machine.tick(at(20));
    assert_eq!(
        (machine.state(), machine.reason()),
        (State::Present, "no_sample")
    );
}

#[test]
fn a_clock_jump_after_sleep_or_a_stall_narrows() {
    // The wall clock leaves the monotonic clock, as after a host sleep or a time step.
    for wall in [1_000_100 + 3600, 1_000_100 - 3600] {
        let mut machine = Machine::default();
        feed(&mut machine, 100, Ok(4000));
        let jumped = machine.tick(Clock {
            mono: Duration::from_secs(101),
            wall: Duration::from_secs(wall),
        });
        assert!(jumped, "{wall}");
        assert_eq!(
            (machine.state(), machine.reason()),
            (State::Present, "clock_jump")
        );
    }
    // Both clocks advance but the loop did not run.
    let mut machine = Machine::default();
    feed(&mut machine, 100, Ok(4000));
    assert!(machine.tick(at(115)));
    assert_eq!(machine.state(), State::Present);
}

#[test]
fn the_budget_file_caps_cores_and_a_stale_or_bad_file_falls_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    assert_eq!(cap_from(&path, 100), None, "no file is an unmanaged host");
    let mut budget = Budget {
        cores: 24,
        present_cores: 4,
        state: State::Away,
        idle_s: Some(1900),
        reason: "idle".into(),
        at: 1000,
    };
    budget.write(&path).unwrap();
    assert_eq!(cap_from(&path, 1020), Some(24));
    assert_eq!(cap_from(&path, 1021), Some(4), "older than 20 s");
    assert_eq!(cap_from(&path, 900), Some(4), "written in the future");
    budget.cores = 0;
    budget.write(&path).unwrap();
    assert_eq!(cap_from(&path, 1000), Some(1));
    std::fs::write(&path, b"not json").unwrap();
    assert_eq!(cap_from(&path, 1000), Some(6));
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(cap_from(&path, 1000), Some(6), "unreadable");
}

#[test]
fn build_places_follow_the_budget_and_cap_pool_slots_beside_the_writer_slot() {
    assert_eq!(build_places(6), 1);
    assert_eq!(build_places(24), 4);
    assert_eq!(build_places(2), 1);
    // Unmanaged hosts keep their own count.
    assert_eq!(cap_pool_slots_for(8, None), 8);
    // Slot zero stays the writers'; the check slots are the build places.
    assert_eq!(cap_pool_slots_for(8, Some(6)), 2);
    assert_eq!(cap_pool_slots_for(8, Some(24)), 5);
    assert_eq!(cap_pool_slots_for(1, Some(24)), 1);
}
