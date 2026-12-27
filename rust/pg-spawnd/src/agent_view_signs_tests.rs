use super::tests::{Computer, Sleeper, HERE, NOW};
use crate::agent_view::inventory::local;
use crate::agent_view_processes::Scan;
use crate::agent_view_signs::{limit_s, LEG_STALL_MIN};
use serde_json::{json, Value};
use std::{
    fs,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const TREE: &str = "home/trees/build";

fn record(computer: &Computer, id: &str, sleeper: &Sleeper, more: Value) {
    let mut record = json!({"run_id":id,"status":"running","pid":sleeper.0.id(),
        "pid_start":sleeper.1});
    for (key, value) in more.as_object().unwrap() {
        record[key] = value.clone();
    }
    computer.put(&format!("state/runs/{id}/record.json"), record);
}

fn row<'a>(rows: &'a [Value], name: &str) -> &'a Value {
    let found = rows.iter().find(|row| row["name"] == name);
    found.unwrap_or_else(|| panic!("no {name} in {rows:?}"))
}

#[test]
fn the_limits_are_those_of_the_watchdog() {
    let watchdog = include_str!("../../../src/plangraph/spawner/run_watchdog_limits.py");
    assert!(watchdog.contains("stall_min=25 if role in ('implement', 'fix') else 20"));
    for (role, minutes) in [("implement", 25.0), ("fix", 25.0), ("review", 20.0)] {
        assert_eq!(limit_s(Some(role)), minutes * 60.0, "{role}");
    }
    assert_eq!(limit_s(None), 1200.0);
}

#[test]
fn the_legs_that_get_longer_are_those_of_the_watchdog() {
    let watchdog = include_str!("../../../src/plangraph/spawner/run_watchdog_limits.py");
    let table = watchdog.split_once("LEG_LIMIT_OVERRIDES = {\n").unwrap().1;
    let table = table.split_once("\n}").unwrap().0;
    let legs: Vec<_> = table
        .lines()
        .map(|line| {
            let (leg, limits) = line.trim().split_once("': {'stall_min': ").unwrap();
            let minutes = limits.split_once(',').unwrap().0.parse::<f64>().unwrap();
            (leg.trim_start_matches('\''), minutes)
        })
        .collect();
    assert_eq!(legs, LEG_STALL_MIN);
}

#[test]
fn a_run_without_a_sign_of_life_past_the_limit_of_its_role_is_marked() {
    let computer = Computer::new();
    let runs = [
        ("late-writer", "implement", 1600.0, true),
        ("late-reviewer", "review", 1300.0, true),
        ("writer", "implement", 1300.0, false),
    ];
    let sleepers: Vec<_> = runs.iter().map(|_| Sleeper::new()).collect();
    for ((id, role, silent, _), sleeper) in runs.iter().zip(&sleepers) {
        let more = json!({"role":role,"last_activity_ts":NOW - silent});
        record(&computer, id, sleeper, more);
    }
    let rows = computer.rows();
    for (id, role, silent, quiet) in runs {
        let found = row(&rows, id);
        assert_eq!(found["role"], role, "{found}");
        assert_eq!(found["sign_s"], silent, "{found}");
        assert_eq!(found["quiet"], quiet, "{found}");
    }
}

#[test]
fn a_claude_session_gives_its_newest_sign_from_its_registry_or_transcript() {
    let computer = Computer::new();
    computer.process(21, 1, 100, &["claude"], TREE);
    computer.put(
        "home/.claude/sessions/21.json",
        json!({"pid":21,"procStart":"10000","sessionId":"abc","status":"busy",
            "updatedAt":((NOW - 3000.0) * 1000.0) as u64}),
    );
    assert_eq!(computer.rows()[0]["sign_s"], 3000.0);
    assert_eq!(computer.rows()[0]["quiet"], true);
    let folder: String = computer
        .path(TREE)
        .to_str()
        .unwrap()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let at = format!("home/.claude/projects/{folder}/abc.jsonl");
    computer.put(&at, "{}\n");
    let written = UNIX_EPOCH + Duration::from_secs_f64(NOW - 50.0);
    let file = fs::File::options()
        .write(true)
        .open(computer.path(&at))
        .unwrap();
    file.set_modified(written).unwrap();
    assert_eq!(computer.rows()[0]["sign_s"], 50.0);
    assert_eq!(computer.rows()[0]["quiet"], false);
}

#[test]
fn a_process_without_any_sign_is_not_marked() {
    let computer = Computer::new();
    computer.process(22, 1, 100, &["codex", "exec"], TREE);
    let rows = computer.rows();
    assert_eq!(rows[0]["sign_s"], Value::Null);
    assert_eq!(rows[0]["quiet"], false);
    assert_eq!(rows[0]["host"], HERE);
}

/// A real supervised writer with no output is timed from its launch.
#[test]
fn a_writer_that_never_printed_is_silent_since_its_launch() {
    use pg_worker_core::run::group::Confinement;
    use pg_worker_core::run::record::{new_job_id, new_run_id, RunRecord};
    use pg_worker_core::run::supervise::{start, Config, RunSpec, Runtime};
    let computer = Computer::new();
    let state = computer.path("state");
    let id = new_run_id();
    let handle = start(
        &Runtime::new(Config {
            state_dir: state.clone(),
            // CI runs the test binary without a systemd user manager.
            confinement: Confinement::Plain,
            ..Config::default()
        }),
        RunSpec {
            run_id: id.clone(),
            job_id: new_job_id(),
            program: "/bin/sleep".into(),
            args: vec!["60".into()],
            cwd: state.clone(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            stdin: None,
            base: json!({"role":"implement"}).as_object().unwrap().clone(),
            events: vec![],
            finish: None,
            allow_shas: Default::default(),
        },
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let record = RunRecord::read(&state, &id).map(|record| record.to_value());
        if record
            .as_ref()
            .is_ok_and(|record| record["status"] == "running")
        {
            break;
        }
        if handle.is_finished() || Instant::now() >= until {
            handle.cancel();
            handle.join().unwrap();
            let record = RunRecord::read(&state, &id).map(|record| record.to_value());
            panic!("the writer did not start: {record:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let later = |minutes: f64| {
        let now = now.as_secs_f64() + minutes * 60.0;
        let view = local(
            &computer.path("home"),
            &state,
            HERE,
            now,
            Some(Ok(Scan {
                agents: Vec::new(),
                failures: Default::default(),
            })),
        );
        view["agents"][0].clone()
    };
    let (early, late) = (later(10.0), later(26.0));
    handle.cancel();
    handle.join().unwrap();
    assert_eq!(early["state"], "running", "{early}");
    assert_eq!(early["quiet"], false, "{early}");
    assert_eq!(late["quiet"], true, "{late}");
    assert!(late["sign_s"].as_f64().unwrap() >= 25.0 * 60.0, "{late}");
}

/// A worktree switch moves the transcript of a session into another project folder.
#[test]
fn a_transcript_in_another_project_folder_is_a_sign_of_life() {
    let computer = Computer::new();
    computer.process(21, 1, 100, &["claude"], TREE);
    computer.put(
        "home/.claude/sessions/21.json",
        json!({"pid":21,"procStart":"10000","sessionId":"abc","status":"busy",
            "updatedAt":((NOW - 3000.0) * 1000.0) as u64}),
    );
    let at = "home/.claude/projects/-elsewhere-worktree/abc.jsonl";
    computer.put(at, "{}\n");
    let file = fs::File::options()
        .write(true)
        .open(computer.path(at))
        .unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs_f64(NOW - 50.0))
        .unwrap();
    assert_eq!(computer.rows()[0]["sign_s"], 50.0);
    assert_eq!(computer.rows()[0]["quiet"], false);
}

#[test]
fn a_folder_that_is_a_users_own_has_no_name() {
    let computer = Computer::new();
    computer.process(31, 1, 100, &["codex", "exec"], "media/carol");
    computer.process(32, 1, 100, &["codex", "exec"], "run/media/dave");
    for row in computer.rows() {
        assert_eq!(row["folder"], Value::Null, "{row}");
    }
}
