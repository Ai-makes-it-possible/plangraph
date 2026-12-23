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

/// The names and states of the listed rows, in order of the names.
#[cfg(target_os = "linux")]
fn states(data: &Value) -> Vec<(String, String)> {
    let mut rows: Vec<_> = data["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| [&row["name"], &row["state"]].map(|v| v.as_str().unwrap().to_owned()))
        .map(|[name, state]| (name, state))
        .collect();
    rows.sort();
    rows
}

#[cfg(target_os = "linux")]
fn pairs(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    rows.iter()
        .map(|(name, state)| (name.to_string(), state.to_string()))
        .collect()
}

/// A process id may have passed to another process: only its start time says whose it is.
#[cfg(target_os = "linux")]
#[test]
fn a_living_process_id_proves_nothing_without_its_start_time() {
    let home = fixture();
    empty_sources(&home);
    let mut other = Command::new("sleep").arg("30").spawn().unwrap();
    let pid = other.id();
    let mut workers = serde_json::Map::new();
    for (kind, start) in [
        ("missing", None),
        ("empty", Some("")),
        ("different", Some("1")),
    ] {
        for state in ["done", "working"] {
            let id = format!("{kind}-{state}");
            put(
                &home,
                &format!(".claude/jobs/{id}/state.json"),
                json!({"state":state,"sessionId":format!("s-{id}"),"name":id}),
            );
            let mut worker = json!({"pid":pid});
            if let Some(start) = start {
                worker["procStart"] = json!(start);
            }
            workers.insert(id, worker);
        }
    }
    put(
        &home,
        ".claude/daemon/roster.json",
        json!({"workers":workers}),
    );
    let data = local(&home, &home.join("state"), "local", 0.0);
    other.kill().unwrap();
    other.wait().unwrap();
    // As with no roster: what says it is over stays away, the rest is undecided. A different
    // start time says that the recorded process is gone.
    let undecided = [("empty-working", "unknown"), ("missing-working", "unknown")];
    assert_eq!(states(&data), pairs(&undecided), "{data}");
    cleanup(&home);
}

#[cfg(target_os = "linux")]
#[test]
fn a_launched_session_is_one_row_with_the_state_of_its_job() {
    let home = fixture();
    empty_sources(&home);
    let own = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), own).unwrap();
    let live = json!({"pid":own,"procStart":start.to_string()});
    for (id, state) in [("between", "done"), ("asking", "blocked")] {
        let session = format!("s-{id}");
        put(
            &home,
            &format!("state/sessions/{id}.json"),
            json!({"state":"running","session_id":session,"job_id":id,"name":id}),
        );
        put(
            &home,
            &format!(".claude/jobs/{id}/state.json"),
            json!({"state":state,"sessionId":session,"name":"own name"}),
        );
    }
    put(
        &home,
        ".claude/daemon/roster.json",
        json!({"workers":{"between":live,"asking":live}}),
    );
    let data = local(&home, &home.join("state"), "local", 0.0);
    let rows = [("asking", "blocked"), ("between", "waiting")];
    assert_eq!(states(&data), pairs(&rows), "{data}");
    cleanup(&home);
}

#[test]
fn the_written_line_is_one_line_for_every_name() {
    let failed = json!([{"source":"runs","reason":"denied"}]);
    let data = json!({"hosts":[
        {"host":"a\nb\r\tc\u{1b}[31m\u{2028}d","readable":true,"agents":[],
            "failed_sources":failed}]});
    let line = summary(&data);
    assert!(
        !line.contains(|c: char| c.is_control() || c == '\u{2028}'),
        "{line:?}"
    );
    assert!(
        line.ends_with("failed sources: a?b??c?[31m?d runs"),
        "{line}"
    );
}

/// The layout of `pg-spawnd session`: its launch spec under the routing state, and beside it
/// the run record of the launcher, which holds the session id and lives while the launcher does.
#[cfg(target_os = "linux")]
#[test]
fn a_session_of_the_fleet_launcher_is_one_row_with_the_state_of_its_job() {
    let home = fixture();
    empty_sources(&home);
    let state = home.join("state");
    let own = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), own).unwrap();
    let live = json!({"pid":own,"procStart":start.to_string()});
    let (session, name) = ("0a1b2c3d-0000-4000-8000-000000000001", "writer-0001");
    let mut run = pg_spawnd::external_run::Registered::start(
        state.clone(),
        json!({"run_kind":"fleet-session","fleet_session_name":name,"host":"local",
            "role":"implement","harness":"claude"}),
    )
    .unwrap();
    run.save("session_id", json!(session)).unwrap();
    let routing = pg_worker_core::shadow_follow::state_dir(&home, None);
    let spec = json!({"session_name":name,"session_id":session,"job_id":&session[..8],
        "run_id":run.id(),"name":"writer"});
    let launched = routing.join(format!("launch/sessions/{name}.json"));
    fs::create_dir_all(launched.parent().unwrap()).unwrap();
    fs::write(launched, spec.to_string()).unwrap();
    put(
        &home,
        &format!(".claude/jobs/{}/state.json", &session[..8]),
        json!({"state":"done","sessionId":session,"name":"own name"}),
    );
    put(
        &home,
        ".claude/daemon/roster.json",
        json!({"workers":{&session[..8]:live,
            "both":{"sessionId":"s-both","pid":own,"procStart":start.to_string()}}}),
    );
    // A session record and a run record of one session are one row as well.
    let both = json!({"run_id":"run-other","status":"running","session_id":"s-both",
        "name":"both","proc":{"pid":own,"start_time":start}});
    put(&home, "state/runs/run-other/record.json", both);
    put(
        &home,
        "state/sessions/both.json",
        json!({"state":"running","session_id":"s-both","name":"again"}),
    );
    let data = local(&home, &state, "local", 0.0);
    let rows = [("both", "running"), (name, "waiting")];
    assert_eq!(states(&data), pairs(&rows), "{data}");
    cleanup(&home);
}

/// Runs are read before session records, so each order of proof is tried.
#[cfg(target_os = "linux")]
#[test]
fn of_the_records_of_one_session_the_proven_one_is_listed() {
    let home = fixture();
    empty_sources(&home);
    let own = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), own).unwrap();
    let proc = json!({"pid":own,"start_time":start});
    let proven = json!({"pid":own,"procStart":start.to_string()});
    let mut workers = serde_json::Map::new();
    for (id, run, worker) in [
        // The run that is read first proves nothing; the session record is live.
        ("later", json!({"status":"running"}), Some(proven.clone())),
        // The run is live; the session record's worker has no start time.
        (
            "first",
            json!({"status":"running","proc":proc}),
            Some(json!({"pid":own})),
        ),
        // The run proves nothing; the session record has no worker, so it is over.
        ("over", json!({"status":"running"}), None),
    ] {
        let session = format!("s-{id}");
        let mut run = run;
        run["run_id"] = json!(format!("run-{id}"));
        run["session_id"] = json!(session);
        run["name"] = json!(format!("run {id}"));
        put(&home, &format!("state/runs/run-{id}/record.json"), run);
        put(
            &home,
            &format!("state/sessions/{id}.json"),
            json!({"state":"running","session_id":session,"name":format!("session {id}")}),
        );
        if let Some(mut worker) = worker {
            worker["sessionId"] = json!(session);
            workers.insert(id.to_owned(), worker);
        }
    }
    // A record that is over does not silence a job that lives.
    put(
        &home,
        "state/runs/run-exited/record.json",
        json!({"run_id":"run-exited","status":"completed","session_id":"s-exited"}),
    );
    put(
        &home,
        ".claude/jobs/exited/state.json",
        json!({"state":"done","sessionId":"s-exited","name":"job exited"}),
    );
    let mut worker = proven;
    worker["sessionId"] = json!("s-exited");
    workers.insert("exited".to_owned(), worker);
    put(
        &home,
        ".claude/daemon/roster.json",
        json!({"workers":workers}),
    );
    let data = local(&home, &home.join("state"), "local", 0.0);
    let rows = [
        ("job exited", "waiting"),
        ("run first", "running"),
        ("session later", "running"),
    ];
    assert_eq!(states(&data), pairs(&rows), "{data}");
    cleanup(&home);
}
