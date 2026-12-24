#![cfg(unix)]
#[path = "common/binary.rs"]
mod binary;
#[path = "common/watch.rs"]
mod watch;

use pg_worker_core::worker_host::{Phase, Store};
use serde_json::{json, Value};
use std::{fs, process::Command, time::Duration};
use watch::Watch;

#[test]
fn the_first_miss_emits_one_alert_and_recovery_keeps_the_affected_runs() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let config = root.join("plangraph");
    let state = root.join("state");
    let bin = root.join("bin");
    let row = state.join("runs/run-example");
    for dir in [&config, &row, &bin] {
        fs::create_dir_all(dir).unwrap();
    }
    let host = |id: &str, transport: &str| {
        json!({
            "id":id,"aliases":[],"transport":transport,"os":"linux",
            "state_dir":state,"session_mb":1,"roles":["implement"],
            "caps":{"max_runs":2,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":1}},
            "repos":{}
        })
    };
    fs::write(
        config.join("hosts.json"),
        json!({"version":1,"self":"observer","hosts":[host("observer","local"),host("worker","ssh")]}).to_string(),
    )
    .unwrap();
    fs::write(
        row.join("record.json"),
        r#"{"run_id":"run-example","host":"worker","status":"running"}"#,
    )
    .unwrap();
    for program in ["ssh", "tailscale"] {
        let file = bin.join(program);
        pg_worker_core::executable_test_support::write_private_executable(
            &file,
            format!("#!/bin/sh\nprintf '%s\n' {program} >> \"$FIXTURE_ROOT/probe-log\"\nif [ ! -f \"$FIXTURE_ROOT/reachable\" ]; then exit 255; fi\n"),
        );
    }
    let tick = || {
        let result = Command::new(binary::spawnd())
            .arg("worker-liveness")
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("XDG_CONFIG_HOME", root)
            .env("FIXTURE_ROOT", root)
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    };
    let store = Store::new(&state, "worker").unwrap();
    let events = || {
        fs::read_dir(state.join("watchdog/outbox"))
            .into_iter()
            .flatten()
            .map(|entry| -> Value {
                serde_json::from_slice(&fs::read(entry.unwrap().path()).unwrap()).unwrap()
            })
            .collect::<Vec<_>>()
    };
    tick();
    assert_eq!(store.phase().unwrap(), Phase::Unreachable);
    assert_eq!(events().len(), 1);
    assert_eq!(events()[0]["rule"], "worker-host-unreachable");
    assert_eq!(events()[0]["host"], "worker");
    tick();
    assert_eq!(store.phase().unwrap(), Phase::Unreachable);
    tick();
    assert_eq!(events().len(), 1);
    assert_eq!(events()[0]["unknown_run_ids"], json!(["run-example"]));

    fs::remove_file(row.join("record.json")).unwrap();
    fs::write(root.join("reachable"), "").unwrap();
    tick();
    assert_eq!(store.phase().unwrap(), Phase::Ready);
    let emitted = events();
    assert_eq!(emitted.len(), 2);
    let clear = emitted
        .iter()
        .find(|event| event["rule"] == "worker-host-recovered")
        .unwrap();
    assert_eq!(clear["unknown_run_ids"], json!(["run-example"]));
    let calls = fs::read_to_string(root.join("probe-log")).unwrap();
    assert_eq!(calls.lines().filter(|line| *line == "ssh").count(), 6);
    assert_eq!(calls.lines().filter(|line| *line == "tailscale").count(), 4);
}

#[test]
fn delivery_continues_past_failed_events_and_quarantines_permanent_refusals() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let config = root.join("plangraph");
    let state = root.join("state");
    let outbox = state.join("watchdog/outbox");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&outbox).unwrap();
    fs::write(
        config.join("hosts.json"),
        json!({"version":1,"self":"observer","hosts":[{
            "id":"observer","aliases":[],"transport":"local","os":"linux",
            "state_dir":state,"session_mb":1,"roles":[],
            "caps":{"max_runs":1,"max_writers":0,"max_seats":0,"max_sessions":0,"mem_floor_mb":1},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"repos":{}
        }]})
        .to_string(),
    )
    .unwrap();
    let names = ["retry", "refused", "success"].map(|name| {
        format!(
            "{:020}-worker-host-{name}.json",
            match name {
                "retry" => 1,
                "refused" => 2,
                _ => 3,
            }
        )
    });
    for name in &names {
        fs::write(outbox.join(name), "{}").unwrap();
    }
    // A delivered alert that cannot be removed: the bridge leaves a directory in its place, which
    // refuses the unlink, also for root.
    let stuck = format!("{:020}-worker-host-stuck.json", 4);
    fs::write(outbox.join(&stuck), "{}").unwrap();
    let bridge = root.join("plangraph-bridge");
    fs::create_dir(&bridge).unwrap();
    let executable = bridge.join("plangraph");
    pg_worker_core::executable_test_support::write_private_executable(
        &executable,
        "#!/bin/sh\ncase \"$2\" in\n*-retry.json) echo 'keeper unreachable' >&2; exit 1;;\n*-refused.json) exit 3;;\n*-stuck.json) /usr/bin/rm \"$2\"; /usr/bin/mkdir \"$2\";;\nesac\n",
    );
    let result = Command::new(binary::spawnd())
        .args(["worker-liveness", "--deliver"])
        .env("PLANGRAPH_SPAWN_STATE", &state)
        .env("XDG_CONFIG_HOME", root)
        .env("PATH", &bridge)
        .output()
        .unwrap();
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    let retried = format!(
        "{} Keeper did not acknowledge worker alert (host-link-deliver exit 1)",
        names[0]
    );
    assert!(stderr.contains(&retried), "{stderr}");
    assert!(!stderr.contains("keeper unreachable"), "{stderr}");
    assert!(stderr.contains(&format!("{} Keeper refused worker alert", names[1])));
    let kept = format!(
        "{stuck} could not acknowledge delivered worker alert locally \
         (host-link-deliver exit 0); cannot remove: "
    );
    assert!(stderr.contains(&kept), "{stderr}");
    assert!(outbox.join(&names[0]).exists());
    assert!(state.join("watchdog/rejected").join(&names[1]).exists());
    assert!(!outbox.join(&names[1]).exists());
    assert!(!outbox.join(&names[2]).exists());
}

const ABSENT: &str = r#"echo '{"status":"absent","checks":{"daemon":"absent"}}'"#;

/// A `ready` call that prints a receipt with every check, `binary` and `codex` as given.
fn whole(status: &str, binary: &str, codex: &str) -> String {
    format!(
        r#"echo '{{"status":"{status}","version":"v","checks":{{"binary":"{binary}","state":"ok","adapter":"ok","claude":"ok","codex":"{codex}","agy":"ok","opencode":"ok","gateway":"ok"}}}}'"#
    )
}

#[test]
fn spawnd_ready_alerts_on_missing_daemon() {
    let watch = Watch::new(&["worker"]);
    let ready = whole("ready", "ok", "ok");
    assert!(watch.tick(&ready).is_empty());
    assert!(watch.tick("exit 0").is_empty());
    assert!(watch.tick("exit 255").is_empty());
    assert!(watch.tick("echo 'connection lost'; exit 1").is_empty());
    // A whole receipt over a connection that then failed says nothing.
    assert!(watch.tick(&format!("{ABSENT}; exit 255")).is_empty());
    // Absence has one form.
    let other = r#"echo '{"status":"absent","checks":{"codex":"missing"}}'"#;
    assert!(watch.tick(other).is_empty());
    let events = watch.tick(ABSENT);
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["rule"], "worker-host-daemon-unavailable");
    assert_eq!(events[0]["host"], "worker");
    assert_eq!(events[0]["recipient"], "routing");
    assert_eq!(events[0]["failed_checks"], json!(["daemon"]));
    assert_eq!(watch.tick(ABSENT).len(), 1, "one alert per state");
    for incomplete in [
        "exit 0".to_owned(),
        format!("{ready}; exit 255"),
        r#"echo '{"status":"ready","version":"v","checks":{}}'"#.to_owned(),
        r#"echo '{"status":"ready","version":"v","checks":{"binary":"ok"}}'"#.to_owned(),
        ready.replace(r#""version":"v","#, ""),
        whole("ready", "ok", "missing"),
    ] {
        assert_eq!(watch.tick(&incomplete).len(), 1, "cleared by {incomplete}");
    }
    let events = watch.tick(&whole("unready", "stale", "ok"));
    assert_eq!(events[1]["rule"], "worker-host-daemon-stale");
    assert_eq!(events[1]["down_since"], events[0]["down_since"]);
    let events = watch.tick(&ready);
    assert_eq!(events[2]["rule"], "worker-host-daemon-recovered");
    // A readiness call that never returns is cut off and reads as no answer.
    assert_eq!(watch.tick("exec /usr/bin/sleep 60").len(), 3);
    let state = watch.root.path().join("state");
    assert_eq!(
        Store::new(&state, "worker").unwrap().phase().unwrap(),
        Phase::Ready,
        "the daemon's state leaves placement alone"
    );
}

#[test]
fn spawnd_ready_keeps_its_time_after_a_slow_probe() {
    let watch = Watch::new(&["worker"]);
    fs::write(watch.root.path().join("probe"), "/usr/bin/sleep 6").unwrap();
    let events = watch.tick(&format!("/usr/bin/sleep 10; {ABSENT}"));
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["rule"], "worker-host-daemon-unavailable");
}

#[test]
fn a_failing_delivery_goes_behind_one_not_tried_since() {
    let watch = Watch::new(&[]);
    let outbox = watch.root.path().join("state/watchdog/outbox");
    let first = "00000000000000000001-worker-host-a-1.json";
    let second = "00000000000000000002-worker-host-c-1.json";
    // Both carry the time of their place in the queue.
    let queue = |name: &str, place: u64| {
        fs::write(outbox.join(name), "{}").unwrap();
        fs::File::options()
            .write(true)
            .open(outbox.join(name))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(place))
            .unwrap();
    };
    queue(first, 1);
    assert!(!watch.run(&["--deliver"]).success());
    // Queued after the first one and not reached by that tick.
    queue(second, 2);
    assert!(!watch.run(&["--deliver"]).success());
    let tried = fs::read_to_string(watch.root.path().join("delivered")).unwrap();
    assert_eq!(tried.lines().collect::<Vec<_>>(), [first, second, first]);
}

#[test]
fn a_stale_daemon_with_another_failed_check_is_unavailable() {
    let watch = Watch::new(&["worker"]);
    let events = watch.tick(&whole("unready", "stale", "missing"));
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["rule"], "worker-host-daemon-unavailable");
    assert_eq!(events[0]["failed_checks"], json!(["binary", "codex"]));
}

/// A folder, a link or a pipe in an alert's place is moved aside and reported by one tick only, and
/// the alert queued behind it is delivered.
#[test]
fn an_outbox_entry_that_is_no_file_is_set_aside_once() {
    let watch = Watch::new(&[]);
    let state = watch.root.path().join("state/watchdog");
    let (outbox, rejected) = (state.join("outbox"), state.join("rejected"));
    let name = |place: u32| format!("{place:020}-worker-host-a-1.json");
    let [folder, link, pipe, alert] = [1, 2, 3, 4].map(name);
    fs::create_dir(outbox.join(&folder)).unwrap();
    fs::write(state.join("elsewhere"), "{}").unwrap();
    std::os::unix::fs::symlink(state.join("elsewhere"), outbox.join(&link)).unwrap();
    let made = Command::new("mkfifo").arg(outbox.join(&pipe)).status();
    assert!(made.unwrap().success());
    fs::write(outbox.join(&alert), "{}").unwrap();
    // An entry set aside before under the same name does not keep this one in the outbox.
    fs::create_dir_all(rejected.join(&folder).join("earlier")).unwrap();

    let (status, first) = watch.report(&["--deliver"]);
    assert!(!status.success());
    for entry in [&folder, &link, &pipe] {
        let said = format!("{entry} is no regular file");
        assert_eq!(first.matches(&said).count(), 1, "{first}");
        assert!(outbox.join(entry).symlink_metadata().is_err(), "{entry}");
    }
    assert_eq!(fs::read_dir(&rejected).unwrap().count(), 4);
    assert_eq!(fs::read_to_string(state.join("elsewhere")).unwrap(), "{}");

    let (status, second) = watch.report(&["--deliver"]);
    assert!(!status.success());
    assert!(!second.contains("no regular file"), "{second}");
    let tried = fs::read_to_string(watch.root.path().join("delivered")).unwrap();
    assert_eq!(tried.lines().collect::<Vec<_>>(), [&alert, &alert]);
}

/// A folder set aside earlier under an alert's name does not keep a refused alert in the outbox.
#[test]
fn a_refused_alert_takes_a_free_name_beside_an_earlier_entry() {
    let watch = Watch::new(&[]);
    pg_worker_core::executable_test_support::write_private_executable(
        watch.root.path().join("bin/plangraph"),
        "#!/bin/sh\nexit 3\n",
    );
    let state = watch.root.path().join("state/watchdog");
    let (outbox, rejected) = (state.join("outbox"), state.join("rejected"));
    let alert = "00000000000000000001-worker-host-a-1.json";
    fs::create_dir_all(rejected.join(alert).join("earlier")).unwrap();
    fs::write(outbox.join(alert), "{}").unwrap();

    let (status, said) = watch.report(&["--deliver"]);
    assert!(!status.success());
    assert!(!said.contains("cannot quarantine"), "{said}");
    assert!(outbox.join(alert).symlink_metadata().is_err(), "{said}");
    let moved = rejected.join(format!("{alert}.1"));
    assert_eq!(fs::read_to_string(moved).unwrap(), "{}");
}
