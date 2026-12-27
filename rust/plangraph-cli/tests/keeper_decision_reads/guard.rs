// The decision commit guard and the HTTP request forms that reach it.

const UNCHECKED: &str = "the decisions could not be checked, send it again";

#[test]
fn a_head_that_cannot_be_read_refuses_like_an_unreadable_origin() {
    let Some(mut world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    let before = world.state();
    world.set("deaf");
    let (status, reply) = world.post("apply_ops", world.close_batch(&["A"]));
    assert_eq!(
        (status, reply["error"].as_str(), reply["msg"].as_str()),
        (400, Some("evidence_unverified"), Some(UNREADABLE))
    );
    assert_eq!(world.state(), before);
}

#[test]
fn a_decision_write_with_an_absolute_request_target_is_checked() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    let body = world.close_batch(&["A"]).to_string();
    let (status, reply) = world.post_raw(true, "apply_ops", &body);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
}

#[test]
fn a_number_no_float_holds_in_an_unused_field_keeps_the_check() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    let body = world
        .close_batch(&["A"])
        .to_string()
        .replacen('{', r#"{"unused":1e999,"#, 1);
    let (status, reply) = world.post_raw(false, "apply_ops", &body);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
}

/// End the actual PostgreSQL writer while Git holds the changed head's answer.
#[test]
fn a_database_lost_during_the_roll_back_of_a_moved_head_is_not_run_again() {
    let Some(mut world) = World::start(false) else {
        return;
    };
    world.seed(&["B"]);
    let committed = world.state();
    world.land_before_commit(&[document(&[
        closing(&LANES),
        ("D-0002", "Something else.".to_owned()),
    ])]);
    let origin = world.base().join("origin.git");
    let before = fixture::git(&origin, &["rev-parse", "main"]);
    world.set("hold_answer");
    let post = world.keeper.poster();
    let body = world.close_batch(&["B"]);
    let request = thread::spawn(move || post("apply_ops", body));
    world.wait_until_held();
    let held = Instant::now();
    // Git has the pushed head, which the Keeper can only see after release.
    let moved = fixture::git(&origin, &["rev-parse", "main"]);
    assert_ne!(moved, before);
    let answer = std::fs::read_to_string(world.base().join("ctl/answer")).unwrap();
    assert_eq!(answer, format!("{moved}\trefs/heads/main\n"));
    // End the session that holds the write lock, so the roll back cannot reach the database.
    let ended = world
        .keeper
        .admin
        .query(
            "SELECT pg_terminate_backend(pid, 3000) FROM pg_locks WHERE locktype = 'advisory' \
             AND granted AND database = (SELECT oid FROM pg_database WHERE datname = current_database()) \
             AND objsubid = 2 AND classid = 7366401 AND objid = hashtext(current_schema())::oid",
            &[],
        )
        .unwrap();
    assert_eq!(ended.len(), 1);
    assert!(ended[0].get::<_, bool>(0), "the writer session did not end");
    world.release();
    assert!(
        held.elapsed() < Duration::from_secs(4),
        "the answer was too late"
    );
    let (status, reply) = request.join().unwrap();
    assert_eq!(status, 503, "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
    assert_eq!(world.state(), committed);
}

#[test]
fn a_remote_that_hangs_at_the_commit_holds_the_lock_five_seconds() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    world.set("hang");
    let post = world.keeper.poster();
    let body = world.close_batch(&["A"]);
    let request = thread::spawn(move || post("apply_ops", body));
    let deadline = Instant::now() + Duration::from_secs(20);
    while !world.calls().contains(&"ls-remote".to_owned()) {
        assert!(Instant::now() < deadline, "the head was never asked for");
        thread::sleep(Duration::from_millis(10));
    }
    let started = Instant::now();
    let (status, reply) = world.post("set_priority", json!({"key":"demo:OTHER","n":3}));
    assert_eq!(status, 200, "{reply}");
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(7), "{waited:?}");
    let (status, reply) = request.join().unwrap();
    assert_eq!(
        (status, reply["error"].as_str(), reply["msg"].as_str()),
        (409, Some("conflict"), Some(UNCHECKED))
    );
    // The refused batch left nothing behind: it still applies.
    world.clear("hang");
    let (status, reply) = world.post("apply_ops", world.close_batch(&["A"]));
    assert_eq!(status, 200, "{reply}");
}

#[test]
fn a_right_answer_after_the_five_seconds_commits_nothing() {
    let Some(mut world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    let before = world.state();
    world.set("late");
    let body = world.close_batch(&["A"]).to_string();
    let (status, reply) = world.post_raw(false, "apply_ops", &body);
    assert_eq!(
        (status, reply["error"].as_str(), reply["msg"].as_str()),
        (409, Some("conflict"), Some(UNCHECKED))
    );
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
    assert_eq!(world.state(), before);
}
