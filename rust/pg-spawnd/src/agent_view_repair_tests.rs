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
/// A session between two passes says `done` and lives on; one whose process has ended is gone.
#[cfg(target_os = "linux")]
#[test]
fn a_claude_job_is_listed_while_its_process_lives_whatever_its_state_says() {
    let home = fixture();
    empty_sources(&home);
    let own = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), own).unwrap();
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    let ended = gone.id();
    gone.wait().unwrap();
    for (id, state) in [
        ("between", "done"),
        ("halted", "stopped"),
        ("idling", "idle"),
        ("asking", "blocked"),
        ("over", "done"),
        ("unlisted", "done"),
        ("quiet", "idle"),
    ] {
        put(
            &home,
            &format!(".claude/jobs/{id}/state.json"),
            json!({"state":state,"sessionId":format!("s-{id}"),"name":id}),
        );
    }
    let listed = |data: &Value| -> Vec<(String, String)> {
        let mut rows: Vec<_> = data["agents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| [&row["name"], &row["state"]].map(|v| v.as_str().unwrap().to_owned()))
            .map(|[name, state]| (name, state))
            .collect();
        rows.sort();
        rows
    };
    let pairs = |rows: &[(&str, &str)]| -> Vec<(String, String)> {
        rows.iter()
            .map(|(name, state)| (name.to_string(), state.to_string()))
            .collect()
    };
    // Without a roster nothing proves a process: what says it is over stays away.
    let data = local(&home, &home.join("state"), "local", 20.0);
    let unproven = [
        ("asking", "unknown"),
        ("idling", "unknown"),
        ("quiet", "unknown"),
    ];
    assert_eq!(listed(&data), pairs(&unproven));
    let live = json!({"pid":own,"procStart":start.to_string()});
    put(
        &home,
        ".claude/daemon/roster.json",
        json!({"workers":{"between":live,"halted":live,"idling":live,"asking":live,
            "over":{"pid":ended,"procStart":"1"}}}),
    );
    let data = local(&home, &home.join("state"), "local", 20.0);
    let living = [
        ("asking", "blocked"),
        ("between", "waiting"),
        ("halted", "waiting"),
        ("idling", "idle"),
    ];
    assert_eq!(listed(&data), pairs(&living), "{data}");
    cleanup(&home);
}
