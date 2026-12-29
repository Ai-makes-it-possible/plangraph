use super::*;
use crate::agent_view_projection::unavailable;
use crate::agent_view_remote::{gather_with, quote, remote, response};
use std::{
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};

fn fixture() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let path = std::env::temp_dir().join(format!(
            "pg-agent-view-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&path) {
            Ok(()) => return path,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create fixture: {e}"),
        }
    }
}

#[test]
fn fixtures_are_isolated_without_clock_progress() {
    let first = fixture();
    let second = fixture();
    assert_ne!(first, second);
    put(&first, "only-first.json", json!({}));
    assert!(!second.join("only-first.json").exists());
    cleanup(&first);
    assert!(second.is_dir());
    cleanup(&second);
}

/// Temp-dir cleanup: Windows may still hold a handle on a file the view just
/// read, so retry briefly and never fail the test on cleanup alone.
fn cleanup(home: &Path) {
    for _ in 0..10 {
        if fs::remove_dir_all(home).is_ok() || !home.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
fn put(home: &Path, path: &str, value: Value) {
    let path = home.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value.to_string()).unwrap();
}
#[test]
fn sources_sidecars_finished_and_bad_rows() {
    let home = fixture();
    let state = home.join(".local/state/plangraph");
    let record = json!({"run_id":"worker","status":"running","started":10,"item_key":"PROJECT:ITEM","credential":"excluded"});
    for path in [
        ".local/state/plangraph/runs/one/record.json",
        ".local/state/plangraph/sessions/one.json",
        ".claude/jobs/one/state.json",
        "lane.json",
    ] {
        put(&home, path, record.clone());
    }
    put(
        &home,
        ".config/autoos/oc-l1.json",
        json!({"lanes":{"one":{"state_file":home.join("lane.json")}}}),
    );
    put(
        &home,
        ".local/state/plangraph/sessions/_counters.json",
        json!({}),
    );
    put(
        &home,
        ".local/state/plangraph/sessions/one.ready.json",
        json!({}),
    );
    put(
        &home,
        ".claude/jobs/done/state.json",
        json!({"state":"done"}),
    );
    let data = local(&home, &state, "local", 20.0);
    assert_eq!(data["agents"].as_array().unwrap().len(), 1);
    assert!(data["agents"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["age_s"] == 10.0 && r["name"] == "worker"));
    assert!(!data.to_string().contains("excluded"));
    fs::write(home.join(".claude/jobs/one/state.json"), "{").unwrap();
    let partial = local(&home, &state, "local", 20.0);
    assert_eq!(partial["readable"], true);
    assert_eq!(partial["failed_sources"], failed("claude-jobs", "invalid"));
    assert_eq!(partial["agents"][0]["runtime"], "spawner-run");
    assert_eq!(
        local(&home, &state, "local", 20.0)["agents"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    cleanup(&home);
}
#[test]
fn unreadable_is_not_zero() {
    let home = fixture();
    put(&home, ".config/autoos/oc-l1.json", json!({"lanes":false}));
    assert_eq!(
        local(&home, &home.join("absent"), "local", 0.0)["readable"],
        false
    );
    cleanup(&home);
}
#[test]
fn plain_entries_are_empty_but_absent_lane_is_unknown() {
    let home = fixture();
    empty_sources(&home);
    put(&home, "state/runs/plain", json!({}));
    put(&home, ".claude/jobs/plain", json!({}));
    let data = local(&home, &home.join("state"), "local", 0.0);
    assert_eq!(data["readable"], true);
    assert_eq!(data["agents"], json!([]));
    put(
        &home,
        ".config/autoos/oc-l1.json",
        json!({"lanes":[{"state_file":home.join("absent.json")}]}),
    );
    let data = local(&home, &home.join("state"), "local", 0.0);
    assert_eq!(data["readable"], true);
    assert_eq!(data["failed_sources"], failed("opencode-lanes", "missing"));
    assert_eq!(data["agents"], json!([]));
    put(&home, "absent.json", json!([]));
    let data = local(&home, &home.join("state"), "local", 0.0);
    assert_eq!(data["failed_sources"], failed("opencode-lanes", "invalid"));
    cleanup(&home);
}
fn empty_sources(home: &Path) {
    for path in ["state/runs", "state/sessions", ".claude/jobs"] {
        fs::create_dir_all(home.join(path)).unwrap();
    }
}
#[test]
fn present_empty_sources_are_zero() {
    let home = fixture();
    empty_sources(&home);
    let data = local(&home, &home.join("state"), "local", 0.0);
    assert_eq!(data["readable"], true);
    assert_eq!(data["reason"], Value::Null);
    assert_eq!(data["agents"], json!([]));
    cleanup(&home);
}
#[test]
fn each_missing_source_directory_is_named() {
    for (path, sources) in [
        ("state/runs", &["runs"][..]),
        ("state/sessions", &["sessions"][..]),
        (".claude/jobs", &["claude-jobs"][..]),
        ("state", &["runs", "sessions"][..]),
    ] {
        let home = fixture();
        empty_sources(&home);
        fs::remove_dir_all(home.join(path)).unwrap();
        let data = local(&home, &home.join("state"), "local", 0.0);
        assert_eq!(data["readable"], true, "{path}");
        let missing: Vec<_> = sources
            .iter()
            .map(|source| json!({"source":source,"reason":"missing"}))
            .collect();
        assert_eq!(data["failed_sources"], json!(missing), "{path}");
        assert_eq!(data["agents"], json!([]));
        cleanup(&home);
    }
}
#[cfg(unix)]
#[test]
fn permission_denied_sources_are_unknown() {
    use std::os::unix::fs::PermissionsExt;
    if Command::new("id").arg("-u").output().unwrap().stdout == b"0\n" {
        assert!(
            std::env::var_os("CI").is_none(),
            "permission coverage requires non-root CI"
        );
        eprintln!("SKIP permission_denied_sources_are_unknown: root bypasses mode 000 permissions");
        return;
    }
    for path in [
        "state",
        "state/runs",
        "state/sessions",
        ".claude/jobs",
        "lane.json",
        "overflow.json",
        ".config/autoos/oc-l1.json",
        "state/runs/one/record.json",
        "state/sessions/one.json",
        ".claude/jobs/one/state.json",
    ] {
        let home = fixture();
        empty_sources(&home);
        for record in [
            "state/runs/one/record.json",
            "state/sessions/one.json",
            ".claude/jobs/one/state.json",
        ] {
            put(&home, record, json!({"name":"worker"}));
        }
        put(&home, "lane.json", json!({"name":"worker"}));
        put(&home, "overflow.json", json!({"hosts":{}}));
        put(
            &home,
            ".config/autoos/oc-l1.json",
            json!({"lanes":[{"state_file":home.join("lane.json")}]}),
        );
        let target = home.join(path);
        let permissions = fs::metadata(&target).unwrap().permissions();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o000)).unwrap();
        let data = local(&home, &home.join("state"), "local", 0.0);
        let overflow = configured_hosts(&home.join("overflow.json"), &Computer::default()).unwrap();
        fs::set_permissions(&target, permissions).unwrap();
        if path == "overflow.json" {
            assert_eq!(overflow[0]["readable"], false);
            assert_eq!(overflow[0]["reason"], "source_unreadable");
            cleanup(&home);
            continue;
        }
        let failed = data["failed_sources"].as_array().unwrap();
        assert!(!failed.is_empty(), "{path}");
        assert!(failed.iter().all(|f| f["reason"] == "denied"), "{path}");
        cleanup(&home);
    }
}
#[test]
fn empty_run_and_job_directories_are_absent() {
    for path in ["state/runs/one", ".claude/jobs/one"] {
        let home = fixture();
        empty_sources(&home);
        fs::create_dir_all(home.join(path)).unwrap();
        let data = local(&home, &home.join("state"), "local", 0.0);
        assert_eq!(data["readable"], true, "{path}");
        assert_eq!(data["reason"], Value::Null, "{path}");
        assert_eq!(data["agents"], json!([]));
        cleanup(&home);
    }
}
#[test]
fn config_read_error_is_unknown() {
    let home = fixture();
    empty_sources(&home);
    fs::create_dir_all(home.join(".config/autoos/oc-l1.json")).unwrap();
    let data = local(&home, &home.join("state"), "local", 0.0);
    assert_eq!(data["readable"], true);
    assert_eq!(
        data["failed_sources"],
        failed("opencode-lanes", "unreadable")
    );
    assert_eq!(data["agents"], json!([]));
    cleanup(&home);
}
#[test]
fn overflow_config_missing_empty_and_unreadable() {
    let home = fixture();
    let config = home.join("overflow.json");
    assert_eq!(configured_hosts(&config, &Computer::default()), None);
    put(&home, "overflow.json", json!({"hosts":{}}));
    assert_eq!(
        configured_hosts(&config, &Computer::default()),
        Some(vec![])
    );
    fs::remove_file(&config).unwrap();
    fs::create_dir(&config).unwrap();
    let hosts = configured_hosts(&config, &Computer::default()).unwrap();
    assert_eq!(hosts[0]["readable"], false);
    assert_eq!(hosts[0]["reason"], "source_unreadable");
    cleanup(&home);
}
#[test]
fn local_run_keeps_configured_remote_hosts_visible_as_unknown() {
    let home = fixture();
    let config = home.join("overflow.json");
    assert_eq!(local_run_hosts(&config, &Computer::default()), None);
    put(
        &home,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":"/x"}}}),
    );
    let hosts = local_run_hosts(&config, &Computer::default()).unwrap();
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0]["host"], "far");
    assert_eq!(hosts[0]["readable"], false);
    assert_eq!(hosts[0]["reason"], "not_collected");
    assert_eq!(hosts[0]["agents"], json!([]));
    fs::remove_file(&config).unwrap();
    fs::create_dir(&config).unwrap();
    assert_eq!(
        local_run_hosts(&config, &Computer::default()).unwrap()[0]["reason"],
        "source_unreadable"
    );
    cleanup(&home);
}
#[test]
fn collector_units_collect_remote_hosts_and_are_ordered() {
    let service = include_str!("../../../deploy/systemd/plangraph-agents-view.service");
    let directives: Vec<_> = service
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with(['#', '[']))
        .collect();
    assert_eq!(
        directives,
        [
            "Description=Agent inventory of the fleet hosts for plangraph render",
            "Before=plangraph-render.service",
            "Type=oneshot",
            "ExecStart=%h/.local/bin/pg-spawnd agents-view --write",
            "TimeoutStartSec=90s",
            "Nice=10",
            "NoNewPrivileges=true",
            "RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6",
        ]
    );
    // A user unit cannot load an address filter, and a private /tmp stops ssh there.
    assert!(!service.contains("IPAddress") && !service.contains("PrivateTmp"));
    let timer = include_str!("../../../deploy/systemd/plangraph-agents-view.timer");
    for line in [
        "OnBootSec=1min",
        "OnUnitActiveSec=5min",
        "AccuracySec=15s",
        "WantedBy=timers.target",
    ] {
        assert!(timer.lines().any(|actual| actual == line));
    }
}
#[test]
fn missing_run_ids_keep_distinct_source_files() {
    let home = fixture();
    for (id, name) in [
        ("one", Value::Null),
        ("two", Value::Null),
        ("three", json!("shared")),
        ("four", json!("shared")),
    ] {
        put(
            &home,
            &format!("state/sessions/{id}.json"),
            json!({"name":name}),
        );
    }
    let data = local(&home, &home.join("state"), "local", 20.0);
    assert_eq!(data["agents"].as_array().unwrap().len(), 4);
    cleanup(&home);
}
#[test]
fn source_failure_does_not_skip_other_sources() {
    let home = fixture();
    let state = home.join("state");
    fs::write(&state, "not a directory").unwrap();
    put(
        &home,
        ".claude/jobs/live/state.json",
        json!({"name":"worker"}),
    );
    let data = local(&home, &state, "local", 20.0);
    assert_eq!(data["failed_sources"].as_array().unwrap().len(), 2);
    assert_eq!(data["agents"].as_array().unwrap().len(), 1);
    cleanup(&home);
}
#[test]
fn identities_are_run_ids_not_names() {
    let home = fixture();
    for id in ["one", "two"] {
        put(
            &home,
            &format!("state/runs/{id}/record.json"),
            json!({"run_id":id,"name":"worker","model":"preferred"}),
        );
        put(
            &home,
            &format!(".claude/jobs/{id}/state.json"),
            json!({"run_id":id,"name":"worker","model":"other"}),
        );
    }
    let data = local(&home, &home.join("state"), "local", 20.0);
    let rows = data["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["model"] == "preferred"));
    cleanup(&home);
}
#[test]
fn remote_validation_and_quotes() {
    assert_eq!(
        remote("remote", &json!({}), Duration::ZERO)["reason"],
        "no_route"
    );
    for bytes in [
        b"invalid".as_slice(),
        br#"{"hosts":["bad"]}"#,
        br#"{"hosts":[{"readable":true,"agents":["bad"]}]}"#,
    ] {
        assert_eq!(response("remote", bytes)["reason"], "invalid_response");
    }
    assert_eq!(
        response("remote", br#"{"hosts":[{"readable":false}]}"#)["readable"],
        false
    );
    assert_eq!(quote("/source with space"), "'/source with space'");
    assert_eq!(quote("a'b"), "'a'\\''b'");
}
#[test]
fn parallel_outer_deadline_and_slack() {
    let entries = json!({"a-held":{},"b-ready":{}})
        .as_object()
        .unwrap()
        .clone();
    let start = Instant::now();
    let clock = std::cell::Cell::new(start);
    let watchdog = Duration::from_secs(30);
    let (started, observed) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let held = std::sync::Mutex::new(held);
    let rows = gather_with(
        &entries,
        Duration::from_millis(20),
        move |host, _, budget| {
            assert_eq!(budget, Duration::from_millis(20));
            started.send(host.to_owned()).unwrap();
            if host == "a-held" {
                let _ = held.lock().unwrap().recv_timeout(watchdog);
            }
            json!({"host":host,"readable":true})
        },
        || clock.get(),
        |host, rx, remaining| {
            if host == "a-held" {
                let mut started = [
                    observed.recv_timeout(watchdog).unwrap(),
                    observed.recv_timeout(watchdog).unwrap(),
                ];
                started.sort();
                assert_eq!(started, ["a-held", "b-ready"]);
                assert_eq!(remaining, Duration::from_millis(270));
                clock.set(start + Duration::from_millis(170));
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
            assert_eq!(remaining, Duration::from_millis(100));
            rx.recv_timeout(watchdog)
        },
    );
    release.send(()).unwrap();
    assert!(rows
        .iter()
        .any(|r| r["host"] == "b-ready" && r["readable"] == true));
    assert!(rows
        .iter()
        .any(|r| r["host"] == "a-held" && r["reason"] == "timeout"));
}
#[path = "agent_view_guard_tests.rs"]
mod guard;
#[path = "agent_view_repair_tests.rs"]
mod repairs;
#[test]
fn private_atomic_projection() {
    let home = fixture();
    let path = home.join("agents-view.json");
    let data = project_view(
        &json!({"hosts":[{"host":"local","readable":true,"agents":[{"credential":"excluded"}]}]}),
    );
    pg_worker_core::run::record_io::atomic_write_private(&path, data.to_string().as_bytes())
        .unwrap();
    assert!(!fs::read_to_string(&path).unwrap().contains("excluded"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    cleanup(&home);
}
#[test]
/// Inventory and per-turn checks use the publication vocabulary's XDG location.
fn inventory_and_head_gate_share_the_xdg_scrub_words() {
    const CHILD: &str = "PG_SCRUB_XDG_FIXTURE";
    if let Some(home) = std::env::var_os(CHILD) {
        let home = Path::new(&home);
        let expected = home.join("xdg/plangraph/scrub-words.txt");
        assert_eq!(scrub_words(home), expected);
        assert_eq!(pg_spawnd::head_gate::scrub_words(), Some(expected));
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let words = home.join("xdg/plangraph/scrub-words.txt");
    fs::create_dir_all(words.parent().unwrap()).unwrap();
    fs::write(words, "fixture\n").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env(CHILD, home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CONFIG_HOME", home.join("xdg"))
        .env_remove("PLANGRAPH_SCRUB_WORDS")
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}

#[test]
fn publish_enforces_the_current_policy_on_a_stale_inventory() {
    let home = fixture();
    let stale = ["pre", "existing", "label"].concat();
    let longer = format!("{stale}-display");
    let secret = ["synthetic", "Credential", "0123456789"].concat();
    put(
        &home,
        ".local/state/plangraph/agents-view.json",
        json!({"generated_at":stale,"hosts":[
            {"host":stale,"readable":true,"reason":null,"agents":[
              {"name":longer,"model":format!("password={secret}"),"state":"idle",
               "item":null,"age_s":1,"runtime":"opencode","host":stale}]},
            {"host":"far","readable":false,"reason":"not_collected","agents":[]}]}),
    );
    let words = home.join("words.txt");
    fs::write(&words, format!("{stale}\n{longer}\n")).unwrap();
    let mut out = Vec::new();
    publish(&home, &words, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        !text.contains(&stale) && !text.contains(&secret) && !text.contains("-display"),
        "{text}"
    );
    let view: Value = serde_json::from_str(&text).unwrap();
    assert!(view["generated_at"].is_null());
    assert_eq!(view["hosts"][1]["reason"], "not_collected");
    fs::remove_file(&words).unwrap();
    let mut out = Vec::new();
    publish(&home, &words, &mut out).unwrap();
    let view: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(view["hosts"][0]["reason"], "scrub_words_unavailable");
    assert_eq!(view["hosts"][0]["agents"], json!([]));
    cleanup(&home);
}
#[test]
fn local_run_hosts_survive_the_stored_projection() {
    let home = fixture();
    put(&home, "overflow.json", json!({"hosts":{"far":{"ssh":"x"}}}));
    let hosts = local_run_hosts(&home.join("overflow.json"), &Computer::default()).unwrap();
    let stored = project_view(&json!({"hosts":hosts}));
    assert_eq!(stored["hosts"][0]["host"], "far");
    assert_eq!(stored["hosts"][0]["reason"], "not_collected");
    cleanup(&home);
}
#[test]
fn publish_refuses_a_stored_inventory_without_a_hosts_array() {
    let home = fixture();
    put(
        &home,
        ".local/state/plangraph/agents-view.json",
        json!({"generated_at":"2026-11-21T06:30:00Z","hosts":null}),
    );
    let words = home.join("words.txt");
    fs::write(&words, "# none\n").unwrap();
    let mut out = Vec::new();
    assert!(publish(&home, &words, &mut out).is_err());
    assert!(out.is_empty());
    cleanup(&home);
}
fn failed(source: &str, reason: &str) -> Value {
    json!([{"source":source,"reason":reason}])
}
fn names(data: &Value) -> Vec<String> {
    let mut names: Vec<_> = data["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}
#[test]
fn one_unreadable_source_keeps_the_rows_and_names_the_failed_one() {
    let home = fixture();
    empty_sources(&home);
    put(&home, "state/runs/good/record.json", json!({"name":"kept"}));
    fs::write(home.join("state/sessions/bad.json"), "{").unwrap();
    let data = local(&home, &home.join("state"), "local", 0.0);
    assert_eq!(data["readable"], true);
    assert_eq!(data["reason"], Value::Null);
    assert_eq!(names(&data), ["kept"]);
    assert_eq!(data["failed_sources"], failed("sessions", "invalid"));
    cleanup(&home);
}
#[cfg(target_os = "linux")]
#[test]
fn a_run_with_a_dead_process_is_absent_and_an_undecided_one_is_unknown() {
    let home = fixture();
    empty_sources(&home);
    let own = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), own).unwrap();
    for (name, record) in [
        (
            "live",
            json!({"status":"running","pid":own,"pid_start":start}),
        ),
        (
            "reused",
            json!({"status":"running","pid":own,"pid_start":start + 1}),
        ),
        (
            "gone",
            json!({"status":"running","supervisor_pid":i32::MAX,"supervisor_pid_start":1}),
        ),
        (
            "ended",
            json!({"status":"timeout","pid":own,"pid_start":start}),
        ),
        ("undecided", json!({"status":"running"})),
    ] {
        let mut record = record;
        record["run_id"] = json!(name);
        put(&home, &format!("state/runs/{name}/record.json"), record);
    }
    let data = local(&home, &home.join("state"), "local", 0.0);
    assert_eq!(names(&data), ["live", "undecided"]);
    for row in data["agents"].as_array().unwrap() {
        let state = if row["name"] == "live" {
            "running"
        } else {
            "unknown"
        };
        assert_eq!(row["state"], state, "{row}");
    }
    cleanup(&home);
}
#[cfg(target_os = "linux")]
#[test]
fn a_claude_job_or_session_runs_only_with_a_live_daemon_worker() {
    let home = fixture();
    empty_sources(&home);
    let own = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), own).unwrap();
    put(
        &home,
        ".claude/jobs/aaaa/state.json",
        json!({"state":"working","sessionId":"s-live","name":"live",
            "respawnFlags":["--model","a-model"],"createdAt":"1970-01-01T00:00:10.500Z"}),
    );
    put(
        &home,
        ".claude/jobs/bbbb/state.json",
        json!({"state":"blocked","sessionId":"s-dead","name":"dead"}),
    );
    put(
        &home,
        "state/sessions/launched.json",
        json!({"state":"running","session_id":"s-gone","job_id":"cccc","name":"gone"}),
    );
    let undecided = local(&home, &home.join("state"), "local", 20.0);
    assert_eq!(names(&undecided), ["dead", "gone", "live"]);
    assert!(undecided["agents"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["state"] == "unknown"));
    put(
        &home,
        ".claude/daemon/roster.json",
        json!({"workers":{"aaaa":{"sessionId":"s-live","pid":own,"procStart":start.to_string()}}}),
    );
    let data = local(&home, &home.join("state"), "local", 20.0);
    assert_eq!(names(&data), ["dead", "live"]);
    assert!(data["agents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["name"] == "dead" && row["state"] == "unknown"));
    let row = data["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "live")
        .unwrap();
    assert_eq!(row["state"], "working");
    assert_eq!(row["model"], "a-model");
    assert_eq!(row["age_s"], 9.5);
    cleanup(&home);
}
#[test]
fn a_silent_host_keeps_its_last_rows_with_their_time_and_its_reason() {
    let previous = json!({"hosts":[{"host":"far","readable":true,
        "collected_at":"2026-11-21T06:00:00Z","agents":[{"name":"worker","item":"proj:ITEM"}]}]});
    let mut data =
        json!({"hosts":[unavailable("far", "timeout"), unavailable("new", "ssh_failed")]});
    carry(&mut data, &previous);
    let collected = chrono::DateTime::parse_from_rfc3339("2026-11-21T06:00:00Z")
        .unwrap()
        .timestamp() as f64;
    mark_stale(&mut data, collected + 900.0);
    let far = &data["hosts"][0];
    assert_eq!(far["readable"], false);
    assert_eq!(far["reason"], "timeout");
    assert_eq!(far["collected_at"], "2026-11-21T06:00:00Z");
    assert_eq!(far["stale"], false);
    assert_eq!(far["agents"][0]["name"], "worker");
    assert_eq!(far["agents"][0]["project"], "proj");
    assert_eq!(far["agents"][0]["collected_at"], "2026-11-21T06:00:00Z");
    assert_eq!(data["hosts"][1]["agents"], json!([]));
    assert_eq!(data["hosts"][1]["collected_at"], Value::Null);
    mark_stale(&mut data, collected + 901.0);
    assert_eq!(data["hosts"][0]["stale"], true);
    assert_eq!(data["hosts"][0]["agents"][0]["stale"], true);
    let stored = project_view(&data);
    assert_eq!(stored["hosts"][0]["agents"][0]["name"], "worker");
    let mut again = json!({"hosts":[unavailable("far", "ssh_failed")]});
    carry(&mut again, &stored);
    assert_eq!(again["hosts"][0]["collected_at"], "2026-11-21T06:00:00Z");
    assert_eq!(again["hosts"][0]["agents"][0]["name"], "worker");
}
#[test]
fn an_unread_remote_names_its_failed_sources_from_the_schema_only() {
    let entry = response(
        "far",
        br#"{"hosts":[{"readable":false,"failed_sources":[
            {"source":"runs","reason":"denied"},
            {"source":"private","reason":"denied"},
            {"source":"runs","reason":"private"}]}]}"#,
    );
    assert_eq!(entry["reason"], "source_unreadable");
    assert_eq!(entry["failed_sources"], failed("runs", "denied"));
}
/// The drive of a computer is what that computer answered over SSH, readable or not.
#[test]
fn a_remote_answer_keeps_the_drive_that_limits_its_disk() {
    for readable in [true, false] {
        let answer = json!({"hosts":[{"readable":readable,"agents":[],"limited_by_drive":"E:"}]});
        let entry = response("far", answer.to_string().as_bytes());
        assert_eq!(entry["limited_by_drive"], "E:", "{entry}");
        // A silent host keeps it with the numbers of its last answer.
        let mut before = entry.clone();
        before["last_contact_at"] = json!("2026-11-21T06:00:00Z");
        before["resources"] = json!({});
        let mut again = json!({"hosts":[unavailable("far", "ssh_failed")]});
        carry(&mut again, &json!({"hosts":[before]}));
        assert_eq!(again["hosts"][0]["limited_by_drive"], "E:", "{again}");
    }
    let answer = br#"{"hosts":[{"readable":true,"agents":[]}]}"#;
    assert!(response("far", answer).get("limited_by_drive").is_none());
}
