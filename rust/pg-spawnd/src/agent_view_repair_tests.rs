use super::*;
use crate::agent_view_remote::hosts_from;

#[cfg(unix)]
#[test]
fn a_roster_of_a_wrong_form_is_a_named_failed_source_and_the_rest_is_collected() {
    for roster in ["[]", "\"text\"", "5", "null", "{}", "{\"workers\":[]}", "{"] {
        let home = fixture();
        empty_sources(&home);
        put(&home, "state/runs/good/record.json", json!({"name":"kept"}));
        put(
            &home,
            ".claude/jobs/aaaa/state.json",
            json!({"state":"working","name":"job"}),
        );
        fs::create_dir_all(home.join(".claude/daemon")).unwrap();
        fs::write(home.join(".claude/daemon/roster.json"), roster).unwrap();
        let data = local(&home, &home.join("state"), "local", 0.0);
        assert_eq!(names(&data), ["job", "kept"], "{roster}");
        assert_eq!(
            data["failed_sources"],
            failed("claude-roster", "invalid"),
            "{roster}"
        );
        let stored = project_view(&json!({"hosts":[data]}));
        assert_eq!(
            stored["hosts"][0]["failed_sources"],
            failed("claude-roster", "invalid"),
            "{roster}"
        );
        cleanup(&home);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn an_exited_process_nobody_reaped_is_ended() {
    let home = fixture();
    empty_sources(&home);
    let mut child = Command::new("true").spawn().unwrap();
    while !pg_worker_core::run::group_unix::leader_exited(&child).unwrap() {
        std::thread::yield_now();
    }
    let pid = child.id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid).unwrap();
    for (name, record) in [
        (
            "identified",
            json!({"status":"running","pid":pid,"pid_start":start}),
        ),
        (
            "bare",
            json!({"status":"running","supervisor_pid":pid,"supervisor_pid_start":null}),
        ),
    ] {
        put(&home, &format!("state/runs/{name}/record.json"), record);
    }
    put(
        &home,
        ".claude/jobs/aaaa/state.json",
        json!({"state":"working","sessionId":"s","name":"job"}),
    );
    put(
        &home,
        ".claude/daemon/roster.json",
        json!({"workers":{"aaaa":{"sessionId":"s","pid":pid,"procStart":start.to_string()}}}),
    );
    let data = local(&home, &home.join("state"), "local", 0.0);
    child.wait().unwrap();
    assert_eq!(data["agents"], json!([]));
    cleanup(&home);
}

#[test]
fn only_the_one_read_says_that_the_configuration_is_missing() {
    let read = |kind| hosts_from(Err(io::Error::from(kind)), |_, _, _| json!({}));
    assert_eq!(read(io::ErrorKind::NotFound), None);
    let denied = read(io::ErrorKind::PermissionDenied).unwrap();
    assert_eq!(denied[0]["failed_sources"], failed("host-config", "denied"));
    // What the read said decides; no file is looked at again.
    let previous = json!({"hosts":[{"host":"here"},{"host":"far"}]});
    let mut data = json!({"hosts":[{"host":"here"}]});
    assert!(!keep_hosts(
        &mut data,
        &previous,
        false,
        &Computer::default()
    ));
    assert!(keep_hosts(&mut data, &previous, true, &Computer::default()));
    assert_eq!(data["hosts"][1]["host"], "far");
    assert_eq!(
        data["hosts"][1]["failed_sources"],
        failed("host-config", "missing")
    );
}
