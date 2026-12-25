//! The fleet's share of a host: stated in the profile, rendered to one slice, refused beyond.
//! Temporary folders stand for the slice's cgroup; no test starts a unit.
#![cfg(target_os = "linux")]

use pg_worker_core::{
    fleet_series::Sample,
    fleet_share::{Share, ROOT_STEP},
    fleet_slice,
    host_profile::HostProfile,
    host_readiness::{Record, SandboxStatus, WRITER_SANDBOX},
    package_placement::{refusal, Candidate, Policy},
    run::{
        group::{Confinement, Grouped, LaunchError, LaunchSpec, Launcher, RunLimits},
        group_unix::{cgroup_path, scope_command},
        record::{RunRecord, Status},
        supervise::{Config, RunSpec},
        supervisor::{Supervisor, SupervisorCfg},
    },
};
use serde_json::{json, Map};
use std::{path::Path, sync::Arc};

const FULL: &str = "cpu_percent = 75\nallowed_cpus = [0, 1, 2, 3]\nmemory_high_mb = 3000\n\
                    memory_max_mb = 4096\ntasks_max = 512\n";
const MB: u64 = 1024 * 1024;

/// Parse a profile holding only the given `[fleet_share]` lines.
fn profile(lines: &str) -> Result<HostProfile, String> {
    HostProfile::parse(&format!(
        "host = \"a-host\"\n[traits]\ncpus = 8\n[fleet_share]\n{lines}"
    ))
}

/// The share of a valid profile.
fn share(lines: &str) -> Share {
    profile(lines).unwrap().fleet_share.unwrap()
}

#[test]
fn a_profile_with_shares_renders_the_slice_properties() {
    assert_eq!(
        share(FULL).slice_dropin(8),
        "[Slice]\nCPUWeight=50\nCPUQuota=600%\nMemoryHigh=3000M\nMemoryMax=4096M\n\
         TasksMax=512\nAllowedCPUs=0,1,2,3\n"
    );
}

#[test]
fn a_missing_value_renders_no_limit() {
    assert_eq!(
        share("memory_max_mb = 100\n").slice_dropin(8),
        "[Slice]\nCPUWeight=50\nMemoryMax=100M\n"
    );
    let none = HostProfile::parse("host = \"a-host\"\n").unwrap();
    assert!(none.fleet_share.is_none());
}

#[test]
fn a_wrong_value_is_refused_with_the_field_name() {
    for (lines, field) in [
        ("cpu_percent = 0\n", "fleet_share.cpu_percent"),
        ("cpu_percent = 101\n", "fleet_share.cpu_percent"),
        ("cpu_percent = \"half\"\n", "fleet_share.cpu_percent"),
        ("allowed_cpus = []\n", "fleet_share.allowed_cpus"),
        ("allowed_cpus = [1, 1]\n", "fleet_share.allowed_cpus"),
        ("allowed_cpus = [8]\n", "fleet_share.allowed_cpus"),
        ("memory_high_mb = -1\n", "fleet_share.memory_high_mb"),
        ("memory_max_mb = 0\n", "fleet_share.memory_max_mb"),
        (
            "memory_high_mb = 2\nmemory_max_mb = 1\n",
            "fleet_share.memory_high_mb",
        ),
        ("tasks_max = 1.5\n", "fleet_share.tasks_max"),
        ("memory = 4\n", "fleet_share.memory"),
    ] {
        let error = profile(lines).unwrap_err();
        assert!(error.contains(field), "{lines:?}: {error}");
    }
}

#[test]
fn a_card_class_chooses_the_weight_and_none_is_the_lowest() {
    for (class, weight) in [
        (None, 100),
        (Some("low"), 100),
        (Some("normal"), 200),
        (Some("high"), 400),
        (Some("urgent"), 100),
    ] {
        assert_eq!(fleet_slice::class_weight(class), weight, "{class:?}");
    }
    let mut base = json!({"role": "implement"});
    fleet_slice::record_class(&json!({}), &mut base);
    assert_eq!(base, json!({"role": "implement"}));
    fleet_slice::record_class(&json!({"priority_class": "high"}), &mut base);
    let limits = RunLimits {
        memory_max: Some("1G".into()),
        ..Default::default()
    };
    let state = tempfile::tempdir().unwrap();
    let written = |run_id, base: &serde_json::Value| {
        let base = base.as_object().unwrap().clone();
        RunRecord::create(state.path(), run_id, "a-host", base, Status::Queued, 1.0).unwrap()
    };
    let chosen = fleet_slice::limits_for(&limits, &written("run-1", &base));
    assert_eq!(chosen.priority_class.as_deref(), Some("high"));
    assert_eq!(chosen.memory_max.as_deref(), Some("1G"));
    assert_eq!(
        fleet_slice::limits_for(&limits, &written("run-2", &json!({}))).priority_class,
        None
    );
}

/// A temporary cgroup of the slice with the given files.
fn slice(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

#[test]
fn a_start_on_a_full_slice_names_the_limit() {
    let used = format!("{}", 3000 * MB);
    let high = format!("{}\n", 4000 * MB);
    let dir = slice(&[
        ("memory.current", &used),
        ("memory.stat", &format!("inactive_file {}\n", 500 * MB)),
        ("memory.high", &high),
        ("memory.max", "max\n"),
        ("pids.current", "3\n"),
        ("pids.max", "max\n"),
    ]);
    let reason = fleet_slice::start_refusal(dir.path(), 2048).unwrap();
    assert!(reason.contains("memory"), "{reason}");
    assert!(reason.contains("4000 MB"), "{reason}");
    assert_eq!(fleet_slice::start_refusal(dir.path(), 1024), None);

    let dir = slice(&[("pids.current", "512\n"), ("pids.max", "512\n")]);
    let reason = fleet_slice::start_refusal(dir.path(), 2048).unwrap();
    assert!(reason.contains("512 processes"), "{reason}");
    let empty = slice(&[]);
    assert_eq!(fleet_slice::start_refusal(empty.path(), 2048), None);
}

/// The one run of these tests: `true` in `dir`, with `base` as its record's start.
fn run_spec(dir: &Path, base: Map<String, serde_json::Value>) -> RunSpec {
    RunSpec {
        run_id: "run-1".into(),
        job_id: "job-1".into(),
        program: "true".into(),
        args: vec![],
        cwd: dir.into(),
        env: vec![],
        stdin: None,
        base,
        events: Default::default(),
        finish: Default::default(),
        allow_shas: Default::default(),
    }
}

/// A launcher on a full share: it must never be asked to launch.
struct Full;
impl Launcher for Full {
    fn refusal(&self, _: &Confinement) -> Option<String> {
        Some("fleet share: full".into())
    }
    fn launch(
        &self,
        _: &str,
        _: &LaunchSpec<'_>,
        _: &Confinement,
        _: &RunLimits,
    ) -> Result<Grouped, LaunchError> {
        unreachable!("a refused start launches nothing")
    }
}

#[test]
fn the_supervisor_refuses_a_start_beyond_the_share_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let supervisor = Supervisor::with_launcher(
        SupervisorCfg::new(Config {
            state_dir: dir.path().into(),
            ..Default::default()
        }),
        Arc::new(Full),
    )
    .unwrap();
    let error = supervisor
        .start(run_spec(dir.path(), Map::new()))
        .unwrap_err();
    assert_eq!(error.to_string(), "fleet share: full");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// A launcher that keeps the scope command of the limits it is handed and launches nothing.
struct Captured(std::sync::Mutex<std::sync::mpsc::Sender<Vec<String>>>);
impl Launcher for Captured {
    fn launch(
        &self,
        unit: &str,
        spec: &LaunchSpec<'_>,
        _: &Confinement,
        limits: &RunLimits,
    ) -> Result<Grouped, LaunchError> {
        let command = scope_command(unit, "agent-runs.slice", limits, spec, &[]);
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        self.0.lock().unwrap().send(args).unwrap();
        Err(LaunchError::ScopeNotEntered)
    }
}

#[test]
fn a_started_run_takes_the_weight_of_the_class_on_its_card() {
    for (class, weight) in [(Some("high"), "CPUWeight=400"), (None, "CPUWeight=100")] {
        let dir = tempfile::tempdir().unwrap();
        let (sender, commands) = std::sync::mpsc::channel();
        let supervisor = Supervisor::with_launcher(
            SupervisorCfg::new(Config {
                state_dir: dir.path().into(),
                ..Default::default()
            }),
            Arc::new(Captured(sender.into())),
        )
        .unwrap();
        let mut record = json!({});
        fleet_slice::record_class(&json!({"priority_class": class}), &mut record);
        supervisor
            .start(run_spec(dir.path(), record.as_object().unwrap().clone()))
            .unwrap();
        let args = commands
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        assert!(args.iter().any(|arg| arg == weight), "{class:?}: {args:?}");
        assert!(supervisor.wait_finished("run-1", std::time::Duration::from_secs(30)));
    }
}

#[test]
fn placement_refuses_a_host_beyond_its_share() {
    let candidate = |load| Candidate {
        id: "a-host".into(),
        workstation: false,
        ssh: None,
        sample: Some(Sample {
            host: "a-host".into(),
            ts: 100,
            cpu_load: Some(load),
            mem_avail_mb: Some(64_000),
            cores: 8,
            reachable: true,
            ..Sample::default()
        }),
        readiness: Some(Record {
            host: "a-host".into(),
            sandbox: WRITER_SANDBOX.into(),
            checked_at: 100,
            errors: vec![],
            profile_drift: vec![],
            sandbox_status: SandboxStatus::from_probe(Ok(())),
            postgres_test_fixture: None,
        }),
    };
    let with = |lines: &str| {
        let mut policy = Policy::default();
        policy.shares.insert("a-host".into(), Ok(share(lines)));
        policy
    };
    assert_eq!(refusal(&candidate(3.0), &Policy::default(), 100), None);
    assert_eq!(
        refusal(&candidate(3.0), &with("cpu_percent = 50\n"), 100),
        None
    );
    let reason = refusal(&candidate(4.5), &with("cpu_percent = 50\n"), 100).unwrap();
    assert!(reason.contains("fleet share"), "{reason}");
    assert!(reason.contains("cores"), "{reason}");
    let reason = refusal(&candidate(1.0), &with("memory_max_mb = 1000\n"), 100).unwrap();
    assert!(reason.contains("fleet share"), "{reason}");
    assert!(reason.contains("1000 MB"), "{reason}");
}

#[test]
fn profiles_of_a_checkout_give_placement_its_shares() {
    let checkout = tempfile::tempdir().unwrap();
    let hosts = checkout.path().join("configuration/hosts");
    std::fs::create_dir_all(&hosts).unwrap();
    std::fs::write(
        hosts.join("a-host.toml"),
        "host = \"a-host\"\n[fleet_share]\ntasks_max = 9\n",
    )
    .unwrap();
    std::fs::write(
        hosts.join("b-host.toml"),
        "host = \"b-host\"\n[fleet_share]\ntasks_max = 0\n",
    )
    .unwrap();
    let mut policy = Policy::default();
    policy.apply_shares(checkout.path(), ["a-host", "b-host", "c-host"]);
    assert_eq!(
        policy.shares.keys().collect::<Vec<_>>(),
        ["a-host", "b-host"]
    );
    assert!(policy.shares["a-host"].is_ok());
    let error = policy.shares["b-host"].as_ref().unwrap_err();
    assert!(error.contains("fleet_share.tasks_max"), "{error}");
}

/// The cgroup files of a slice that enforces `FULL` on eight threads.
const ENFORCED: [(&str, &str); 6] = [
    ("cpu.max", "600000 100000\n"),
    ("cpu.weight", "50\n"),
    ("memory.high", "3145728000\n"),
    ("memory.max", "4294967296\n"),
    ("pids.max", "512\n"),
    ("cpuset.cpus", "0-3\n"),
];

#[test]
fn the_read_back_names_a_property_that_differs() {
    let dir = slice(&ENFORCED);
    let all = "cpuset cpu io memory pids";
    assert_eq!(
        share(FULL).read_back(dir.path(), all, 8),
        Vec::<String>::new()
    );
    std::fs::write(dir.path().join("memory.max"), "max\n").unwrap();
    std::fs::write(dir.path().join("cpuset.cpus"), "0-7\n").unwrap();
    let found = share(FULL).read_back(dir.path(), all, 8);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].contains("MemoryMax"), "{found:?}");
    assert!(found[1].contains("AllowedCPUs"), "{found:?}");
    let absent = share(FULL).read_back(&dir.path().join("agent.slice"), all, 8);
    assert_eq!(absent.len(), 1, "{absent:?}");
    assert!(absent[0].starts_with("agent.slice "), "{absent:?}");
}

#[test]
fn a_missing_permission_is_named_with_the_root_step() {
    let dir = slice(&ENFORCED);
    let found = share(FULL).read_back(dir.path(), "memory pids", 8);
    let named: Vec<_> = ["CPUWeight", "CPUQuota", "AllowedCPUs"]
        .iter()
        .filter(|property| {
            found
                .iter()
                .any(|line| line.contains(**property) && line.contains(ROOT_STEP))
        })
        .collect();
    assert_eq!(named.len(), 3, "{found:?}");
    assert_eq!(found.len(), 3, "{found:?}");
}

#[test]
fn a_build_from_a_shell_joins_the_tests_slice_only_on_a_host_with_a_share() {
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("XDG_CONFIG_HOME", home.path().join(".config"));
    let drop_in = fleet_slice::drop_in(home.path());
    assert!(drop_in.starts_with(home.path()), "{drop_in:?}");
    let shell = Path::new("/user.slice/session-1.scope");
    let mut calls = Vec::new();
    let mut join = |cgroup: &Path, drop_in: &Path| {
        fleet_slice::join_with(drop_in, cgroup, 42, |command| {
            calls.push(
                command
                    .get_args()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            Ok(())
        })
        .unwrap()
    };
    assert!(!join(shell, &drop_in));
    std::fs::create_dir_all(drop_in.parent().unwrap()).unwrap();
    std::fs::write(&drop_in, "[Slice]\n").unwrap();
    assert!(join(shell, &drop_in));
    let inside = Path::new("/a/agent.slice/agent-runs.slice/x.scope");
    assert!(!join(inside, &drop_in));
    assert_eq!(calls.len(), 1);
    assert!(calls[0].contains("StartTransientUnit"), "{calls:?}");
    assert!(calls[0].contains("PIDs au 1 42"), "{calls:?}");
    assert!(calls[0].contains("Slice s agent-tests.slice"), "{calls:?}");
}

#[test]
fn the_cgroup_path_is_read_from_the_text_of_the_own_process() {
    let text = std::fs::read_to_string("/proc/self/cgroup").unwrap();
    let path = cgroup_path(&text).unwrap();
    assert!(path.is_absolute(), "{path:?}");
    let path = path.to_str().unwrap();
    assert!(text.lines().any(|line| line.ends_with(path)), "{text}");
    assert_eq!(cgroup_path(""), None);
}
