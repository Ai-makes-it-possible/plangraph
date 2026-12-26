#![cfg(unix)]

use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Fleet {
    root: tempfile::TempDir,
}

impl Fleet {
    /// Publish transport fixtures as seen through the normal CLI and registry.
    fn new(hosts: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("config/plangraph")).unwrap();
        fs::create_dir_all(root.path().join("host-ready")).unwrap();
        let entry = |id: &str, transport: &str| {
            json!({
                "id":id, "aliases":[], "transport":transport, "os":"linux", "state_dir":"/fixture/state",
                "remote_placement":true,
                "caps":{"max_runs":8,"max_writers":8,"max_seats":8,"max_sessions":8,"mem_floor_mb":1024},
                "warmup":{"warmup_s":120,"ramp_mb":{"implement":1024,"review":1024,"research":1024,"session":1024}},
                "session_mb":1024, "roles":["implement","review","research","session"], "repos":{}
            })
        };
        let entries: Vec<_> = std::iter::once(entry("origin", "local"))
            .chain(hosts.iter().map(|id| entry(id, "ssh")))
            .collect();
        fs::write(
            root.path().join("config/plangraph/hosts.json"),
            json!({"version":1,"self":"origin","hosts":entries}).to_string(),
        )
        .unwrap();
        let ssh = root.path().join("ssh");
        pg_worker_core::executable_test_support::write_executable(
            &ssh,
            "#!/bin/sh\n             [ \"$2\" = BatchMode=yes ] && [ \"$4\" = ConnectTimeout=3 ] || exit 2\n             for id do :; done\n             if [ \"$id\" = offline ]; then exec sleep 60; fi\n             exec cat \"$FIXTURE_FLEET/$id.json\"\n",
        );
        Self { root }
    }

    /// Give a target both slow readiness and independent live counters.
    fn host(&self, id: &str, load: f64, clock_offset_s: i64, ready_age_s: u64, work: Option<u64>) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let ready = json!({
            "host":id,"ok":true,"checked_at":now.as_secs()-ready_age_s,"disk_free_gb":700,
            "sandbox_ok":true,"tokens_ok":true,"tools_ok":true,"trust_ok":true,
            "keeper_ok":true,"run_root_ok":true,"target_dir_ok":true,
            "cargo_build":{"primary":"/fixture/cargo"}
        });
        fs::write(
            self.root
                .path()
                .join("host-ready")
                .join(format!("{id}.json")),
            ready.to_string(),
        )
        .unwrap();
        let probe = json!({
            "host_id":id,"ts_ms":(now.as_millis() as i64) + clock_offset_s * 1000,
            "os":"linux","cpus":4,"load1":load,"load5":load,
            "mem_total_mb":32768,"mem_available_mb":30000,"swap_total_mb":0,"swap_free_mb":0,
            "swap_in_pages_per_s":0.0,"psi_mem_avg10":0.0,
            "work_free_bytes":work,"work_drive":"/fixture/work",
            "cargo_free_bytes":700_u64 << 30,"cargo_drive":"/fixture/cargo",
            "writer_places":8,"writers_running":0,"cargo_tools_ok":true
        });
        fs::write(
            self.root.path().join(format!("{id}.json")),
            probe.to_string(),
        )
        .unwrap();
    }

    /// Invoke real placement against the isolated transport and state.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
        let path = self.root.path();
        command
            .args(args)
            .env("PLANGRAPH_SPAWN_STATE", path)
            .env("XDG_CONFIG_HOME", path.join("config"))
            .env("FIXTURE_FLEET", path)
            .env("PATH", format!("{}:/usr/bin:/bin", path.display()));
        command
    }

    /// Start one reserving request with its stable run ID.
    fn place(&self, class: &str, hosts: &str, id: &str) -> Command {
        self.command(&[
            "place", "--live", "--class", class, "--hosts", hosts, "--run-id", id,
        ])
    }
}

/// Require the CLI to succeed and emit one well-formed JSON object.
fn choice(command: &mut Command) -> Value {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Read the default private placement log.
fn decisions(root: &Path) -> Vec<Value> {
    let log = root.join("placement/decisions.jsonl");
    assert_eq!(
        fs::metadata(&log).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Live ranking uses the same chooser for writers, reviews and sessions.
#[test]
fn place_live_prefers_less_loaded_host_with_equal_memory() {
    for class in ["reviewer", "session", "writer"] {
        let fleet = Fleet::new(&["busy", "free"]);
        fleet.host("busy", 6.4, 0, 0, Some(80 << 30));
        fleet.host("free", 1.2, 0, 0, Some(80 << 30));
        let answer = choice(&mut fleet.place(class, "busy,free", &format!("run-{class}")));
        assert_eq!(answer["host"], "free", "{class}: {answer}");
        assert_eq!(answer["inputs"].as_object().unwrap().len(), 2);
        assert_eq!(decisions(fleet.root.path()).len(), 1);
    }
}

/// Timeouts and invalid samples refuse only the affected hosts.
#[test]
fn place_live_rejects_unreachable_stale_skewed_and_incomplete_hosts() {
    let fleet = Fleet::new(&[
        "offline",
        "free",
        "skew",
        "stale",
        "oldbinary",
        "low",
        "missingcargo",
    ]);
    fleet.host("free", 0.0, 0, 0, Some(80 << 30));
    fleet.host("skew", 0.0, -31, 0, Some(80 << 30));
    fleet.host("stale", 0.0, 0, 301, Some(80 << 30));
    fleet.host("oldbinary", 0.0, 0, 0, None);
    fleet.host("low", 0.0, 0, 0, Some(1 << 30));
    fleet.host("missingcargo", 0.0, 0, 0, Some(80 << 30));
    let path = fleet.root.path().join("missingcargo.json");
    let mut without_tools: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    without_tools
        .as_object_mut()
        .unwrap()
        .remove("cargo_tools_ok");
    fs::write(path, without_tools.to_string()).unwrap();
    let start = Instant::now();
    let answer = choice(&mut fleet.place(
        "writer",
        "offline,free,skew,stale,oldbinary,low,missingcargo",
        "run-fixture",
    ));
    assert!(start.elapsed() < Duration::from_secs(8));
    assert_eq!(answer["host"], "free", "{answer}");
    for (host, reason) in [
        ("offline", "unknown: host unreachable"),
        ("skew", "clock skew"),
        ("stale", "readiness"),
        ("oldbinary", "unknown: work disk free bytes"),
        ("low", "/fixture/work"),
        ("missingcargo", "cargo tools capability unavailable"),
    ] {
        assert!(
            answer["refusals"].as_array().unwrap().iter().any(|row| {
                row["host"] == host && row["reason"].as_str().unwrap().contains(reason)
            }),
            "{host}: {answer}"
        );
    }
}

/// Parallel starts serialize against the same CPU and writer capacity.
#[test]
fn place_live_eight_simultaneous_calls_only_reserve_three_places() {
    let fleet = Fleet::new(&["worker"]);
    fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
    let choices = std::thread::scope(|scope| {
        (0..8)
            .map(|i| {
                let fleet = &fleet;
                scope.spawn(move || {
                    choice(&mut fleet.place("writer", "worker", &format!("run-request{i}")))
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|child| child.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        choices.iter().filter(|row| row["host"] == "worker").count(),
        3,
        "{choices:?}"
    );
    assert_eq!(
        choices.iter().filter(|row| row["host"].is_null()).count(),
        5
    );
    assert_eq!(decisions(fleet.root.path()).len(), 8);
}

/// A sweep publishes readbacks and shadow requests without taking a reservation.
#[test]
fn place_refresh_publishes_three_roles_and_consecutive_unknowns() {
    let fleet = Fleet::new(&["oldbinary", "worker"]);
    fleet.host("worker", 0.0, 0, 0, Some(120 << 30));
    fleet.host("oldbinary", 0.0, 0, 0, None);
    for streak in 1..=3 {
        let sweep = choice(&mut fleet.command(&["place", "--refresh"]));
        assert_eq!(sweep["hosts"]["oldbinary"]["unknown_sweeps"], streak);
        assert_eq!(sweep["hosts"]["worker"]["unknown_sweeps"], 0);
        assert!(sweep["hosts"]["worker"]["received_at_ms"].is_number());
    }
    for (role, class) in [
        ("implement", "writer"),
        ("review", "reviewer"),
        ("research", "research"),
    ] {
        let path = fleet
            .root
            .path()
            .join("placement-shadow")
            .join(format!("{role}.json"));
        let request: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(request["class"], class);
        assert_eq!(request["hosts"].as_array().unwrap().len(), 3);
    }
    assert!(!fleet.root.path().join("admission-ledger.json").exists());
    assert!(fleet.root.path().join("placement/readings.json").is_file());
}

/// A failure before probing is recorded as unavailable rather than as a start.
#[test]
fn place_live_logs_an_alarm_for_an_invalid_candidate() {
    let fleet = Fleet::new(&["worker"]);
    let error = fleet
        .place("research", "unknown", "run-fixture")
        .output()
        .unwrap();
    assert!(!error.status.success());
    assert!(String::from_utf8_lossy(&error.stderr).contains("placement_unavailable"));
    let rows = decisions(fleet.root.path());
    assert_eq!(rows[0]["alarm"], "placement_unavailable");
    assert!(rows[0]["decision"]["host"].is_null());
}
