use super::*;

#[test]
fn ready_reserves_the_actual_requested_name_without_overwriting_peer_records() {
    let (out, root) = ready_fixture("reserved-launch-name");
    assert!(out.status.success(), "{out:?}");
    let name = fs::read_to_string(root.path().join("requested-name")).unwrap();
    let name = name.trim();
    let records = root.path().join(".local/state/routing/launch/sessions");
    let saved = |name| {
        serde_json::from_slice::<serde_json::Value>(&fs::read(records.join(name)).unwrap()).unwrap()
    };
    assert_eq!(
        saved("build-0001.json")["session_id"],
        "22222222-2222-2222-2222-222222222222"
    );
    assert_eq!(saved("build-0003.json")["session_id"], "saved");
    assert_ne!(name, "build-0002");
    assert_eq!(
        saved(&format!("{name}.json"))["session_id"],
        "33333333-3333-3333-3333-333333333333"
    );
}

#[test]
fn ready_rediscovers_a_transcript_created_by_the_final_roster_read() {
    assert_refused("late-new-transcript");
}

#[test]
fn ready_rediscovers_a_job_link_changed_by_the_final_roster_read() {
    assert_refused("late-link");
}

#[test]
fn ready_refuses_a_missing_state_file_for_a_named_job() {
    assert_refused("missing-job-state");
}

#[test]
fn ready_rechecks_a_peer_that_disappears_while_its_process_is_live() {
    assert_refused("late-vanished");
}

#[test]
fn ready_refuses_an_id_seen_only_by_the_parent() {
    let (_, root) = assert_rejected_successor("parent-baseline");
    assert!(root.path().join("parent-saw").exists());
}

#[test]
fn ready_uses_verified_prompt_aliases_even_when_originals_are_missing() {
    assert_confirmed_successor("missing-original-handoff");
    assert_confirmed_successor("missing-original-card");
}

#[test]
fn ready_refuses_a_stop_requested_during_child_setup() {
    assert_refused("late-stop");
}

#[test]
fn ready_refuses_a_remote_target_even_without_a_local_peer() {
    assert_refused("remote-alone");
}
