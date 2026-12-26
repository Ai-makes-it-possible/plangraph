//! The keeper host takes no new seat or build above its load bound and names a host with room.
#![cfg(target_os = "linux")]

#[path = "common/binary.rs"]
mod binary;
mod common;
#[allow(dead_code)]
#[path = "common/placement.rs"]
mod placement;

use chrono::{DateTime, Utc};
use common::{ChildGuard, McpClient, TempDir};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, SystemTime},
};

fn host(id: &str, root: &Path, roles: &str) -> Value {
    let remote = id != "alpha" && id != "disabled";
    let target = (id != "alpha" && id != "no-route").then_some("fixture");
    json!({
        "id": id, "remote_placement": remote, "ssh_target": target, "aliases": [], "transport": "local", "os": "linux", "state_dir": "/fixture/state",
        "env": {"PG_HOST_ROLES": roles},
        "caps": {"max_runs": 4, "max_writers": 2, "max_seats": 2, "max_sessions": 5,
                 "mem_floor_mb": 1024},
        "warmup": {"warmup_s": 1, "ramp_mb": {}},
        "session_mb": 1, "roles": [],
        "repos": {"plangraph": {"root": root, "live_dir": "/fixture/live",
            "worktrees_root": "/fixture/trees", "remote": "example",
            "import_roots": [], "cache_env": {}}}
    })
}

fn readiness(home: &Path, host: &str, age_s: u64) {
    let dir = home.join(".local/state/plangraph/host-ready");
    fs::create_dir_all(&dir).unwrap();
    let checked_at =
        DateTime::<Utc>::from(SystemTime::now() - Duration::from_secs(age_s)).to_rfc3339();
    fs::write(
        dir.join(format!("{host}.json")),
        json!({"host": host, "ok": true, "checked_at": checked_at}).to_string(),
    )
    .unwrap();
}

/// Supply the memory counters required for a deterministic load probe.
fn write_meminfo(proc: &Path) {
    fs::write(
        proc.join("meminfo"),
        "MemTotal: 8000000 kB\nMemAvailable: 4000000 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
    )
    .unwrap();
}

struct Fixture {
    home: tempfile::TempDir,
    cpus: usize,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        let repo = home.path().join("repo");
        let hosts = [
            host("alpha", &repo, "keeper"),
            host("beta", &repo, "worker"),
            host("gamma", &repo, "worker"),
            host("disabled", &repo, "worker"),
            host("no-route", &repo, "worker"),
        ];
        fs::write(
            config.join("hosts.json"),
            json!({"version": 1, "self": "alpha", "hosts": hosts}).to_string(),
        )
        .unwrap();
        readiness(home.path(), "beta", 5);
        readiness(home.path(), "gamma", 3600);
        readiness(home.path(), "disabled", 5);
        readiness(home.path(), "no-route", 5);
        let cpus = std::thread::available_parallelism().unwrap().get();
        Self { home, cpus }
    }

    fn bound(&self, per_core: f64) {
        let dir = self.home.path().join("repo/configuration/hosts");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("alpha.toml"),
            format!("host = \"alpha\"\ncpu_load_threshold = {per_core:?}\n"),
        )
        .unwrap();
    }

    /// The verb's answer with `per_core` load, or with an unreadable load average.
    fn answer(&self, per_core: Option<f64>, roles: Option<&str>) -> String {
        let proc = tempfile::tempdir().unwrap();
        write_meminfo(proc.path());
        if let Some(per_core) = per_core {
            let load = per_core * self.cpus as f64;
            fs::write(proc.path().join("loadavg"), format!("{load} 0 0 1/1 1\n")).unwrap();
        }
        let mut command = Command::new(binary::spawnd());
        command
            .args(["host", "keeper-load", "--proc"])
            .arg(proc.path())
            .env("HOME", self.home.path())
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME")
            .env_remove("PLANGRAPH_SPAWN_STATE")
            .env_remove("PG_HOST_ROLES");
        if let Some(roles) = roles {
            command.env("PG_HOST_ROLES", roles);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }
}

#[test]
fn worker_hosts_own_review_checkout_and_keeper_load_refuses() {
    let fixture = Fixture::new();
    fixture.bound(1.0);

    let refused = fixture.answer(Some(2.5), None);
    assert!(refused.starts_with("keeper_load: "), "{refused}");
    assert!(
        refused.contains("2.50") && refused.contains("1.00"),
        "{refused}"
    );
    assert!(refused.ends_with("hosts with room: beta"), "{refused}");

    assert_eq!(fixture.answer(Some(0.5), None), "");
    assert_eq!(fixture.answer(Some(2.5), Some("worker")), "");

    let unknown = fixture.answer(None, None);
    assert!(unknown.starts_with("keeper_load_unknown: "), "{unknown}");

    // The bound is a setting of the keeper's host profile.
    fixture.bound(3.0);
    assert_eq!(fixture.answer(Some(2.5), None), "");

    // Without the setting the default bound holds, and with no ready worker none is named.
    fs::remove_dir_all(fixture.home.path().join("repo/configuration")).unwrap();
    fs::remove_dir_all(
        fixture
            .home
            .path()
            .join(".local/state/plangraph/host-ready"),
    )
    .unwrap();
    assert_eq!(fixture.answer(Some(0.7), None), "");
    let alone = fixture.answer(Some(0.9), None);
    assert!(alone.contains("0.80"), "{alone}");
    assert!(
        alone.ends_with("hosts with room: none reports room"),
        "{alone}"
    );
}

/// Whether this host is the keeper is read from its own entry, so an entry of another shape
/// elsewhere stops no worker; a keeper still needs the whole registry.
#[test]
fn a_host_is_judged_by_its_own_registry_entry() {
    let fixture = Fixture::new();
    let answer = |registry: &str| {
        let path = fixture.home.path().join(".config/plangraph/hosts.json");
        fs::write(path, registry).unwrap();
        fixture.answer(Some(0.1), None)
    };
    assert_eq!(answer(r#"{"self":"alpha","hosts":[{"id":"alpha"}]}"#), "");
    assert_eq!(
        answer(
            r#"{"self":"EDGE","hosts":[{"id":"alpha","aliases":["edge"],"env":{"PG_HOST_ROLES":"worker"}}]}"#
        ),
        ""
    );
    for unread in [
        r#"{"self":"ALPHA","hosts":[{"id":"alpha","env":{"PG_HOST_ROLES":"keeper"}}]}"#,
        r#"{"self":"alpha","hosts":[{"id":"beta"}]}"#,
        r#"{"self":"alpha","hosts":[{"id":"alpha","env":[]}]}"#,
        r#"{"self":"alpha","hosts":[{"id":"alpha","env":{"PG_HOST_ROLES":null}}]}"#,
        r#"{"hosts":[{"id":"alpha"}]}"#,
        "not json",
    ] {
        let seen = answer(unread);
        assert!(
            seen.starts_with("keeper_load_unknown: hosts.json"),
            "{unread}: {seen}"
        );
    }
}

/// A keeper registry that names no more than its role, which refuses whatever the load is.
fn unreadable_keeper(config: &Path) {
    fs::create_dir_all(config).unwrap();
    fs::write(
        config.join("hosts.json"),
        r#"{"self":"alpha","hosts":[{"id":"alpha","env":{"PG_HOST_ROLES":"keeper"}}]}"#,
    )
    .unwrap();
}

/// The rooms a daemon names are judged by the worker states under its own `--state`.
#[test]
fn the_daemon_reads_worker_states_under_its_state_directory() {
    let root = TempDir::new();
    let config = root.path().join("config/plangraph");
    fs::create_dir_all(&config).unwrap();
    let repo = root.path().join("repo");
    fs::write(
        config.join("hosts.json"),
        json!({"version": 1, "self": "alpha",
            "hosts": [host("alpha", &repo, "keeper"), host("beta", &repo, "worker")]})
        .to_string(),
    )
    .unwrap();
    let proc = root.path().join("proc");
    fs::create_dir(&proc).unwrap();
    write_meminfo(&proc);
    let cpus = std::thread::available_parallelism().unwrap().get();
    fs::write(proc.join("loadavg"), format!("{cpus} 0 0 1/1 1\n")).unwrap();
    readiness(&root.path().join("isolated-home"), "beta", 5);
    assert!(daemon_spawn_reply(root.path()).contains("hosts with room: beta"));
    let store = pg_worker_core::worker_host::Store::new(root.path(), "beta").unwrap();
    let worker_state = root.path().join("worker-hosts/beta.json");
    fs::create_dir_all(worker_state.parent().unwrap()).unwrap();
    fs::write(
        worker_state,
        r#"{"phase":"unreachable","missed":1,"observed_at":1}"#,
    )
    .unwrap();
    assert_eq!(
        store.phase().unwrap(),
        pg_worker_core::worker_host::Phase::Unreachable
    );
    let seen = daemon_spawn_reply(root.path());
    assert!(seen.contains("keeper_load: "), "{seen}");
    assert!(
        seen.contains("hosts with room: none reports room"),
        "{seen}"
    );
}

/// Ask a daemon whose state directory and inventory are under `root` for one seat.
fn daemon_spawn_reply(root: &Path) -> String {
    let socket = root.join("socket");
    let mut daemon = Command::new(binary::spawnd());
    placement::isolate(&mut daemon, root);
    daemon.env_remove("PG_HOST_ROLES");
    if root.join("proc").is_dir() {
        daemon.env("PG_SPAWND_KEEPER_PROC_ROOT", root.join("proc"));
    }
    let child = daemon
        .args(["serve", "--no-scope", "--host-id", "alpha", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(root)
        .spawn()
        .unwrap();
    let _guard = ChildGuard { child };
    let mut client = McpClient::connect(&socket);
    client.initialize();
    client
        .request(
            "tools/call",
            json!({"name":"plangraph_agent_spawn", "arguments":{
                "role":"research", "prompt":"look",
                "card":{"item_key":"demo:LOADED", "estimate_tokens":1000}
            }}),
        )
        .to_string()
}

/// The daemon starts runs without the Python admission, so it asks for the refusal itself.
#[test]
fn the_daemon_starts_no_seat_on_a_keeper_that_refuses() {
    let root = TempDir::new();
    unreadable_keeper(&root.path().join("config/plangraph"));
    let seen = daemon_spawn_reply(root.path());
    assert!(seen.contains("keeper_load_unknown: hosts.json"), "{seen}");
}

#[test]
fn keeper_unit_outweighs_the_sibling_fleet_slice() {
    let unit = include_str!("../../../deploy/systemd/plangraph-keeper.service");
    let weight: u32 = unit
        .lines()
        .find_map(|line| line.strip_prefix("CPUWeight="))
        .expect("the keeper unit sets a CPU weight")
        .parse()
        .unwrap();
    assert!(unit.lines().any(|line| line == "Slice=-.slice"));
    assert_eq!(pg_worker_core::fleet_slice::SLICE, "agent.slice");
    assert_eq!(pg_worker_core::run::group::RUNS_SLICE, "agent-runs.slice");
    assert_eq!(
        pg_worker_core::fleet_slice::TESTS_SLICE,
        "agent-tests.slice"
    );
    let dropin = pg_worker_core::fleet_share::Share::default().slice_dropin(16);
    let profiled_weight = dropin
        .lines()
        .find_map(|line| line.strip_prefix("CPUWeight="))
        .unwrap()
        .parse::<u32>()
        .unwrap();
    assert!(weight > profiled_weight);
    assert!(weight > 100, "the default slice weight");
}

/// Losing the registry cannot turn a previously known Keeper into a worker.
#[test]
fn missing_registry_leaves_the_local_role_unknown() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.home.path().join(".config/plangraph/hosts.json")).unwrap();
    let seen = fixture.answer(Some(0.1), None);
    assert!(
        seen.starts_with("keeper_load_unknown: hosts.json"),
        "{seen}"
    );
    assert_eq!(fixture.answer(Some(0.1), Some("worker")), "");
}
