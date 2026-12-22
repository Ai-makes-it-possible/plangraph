use super::{observe, Context};
use crate::oversight::{config, probe_fake::FakeProbe};
use pg_worker_core::run::group_unix::CGROUP_V2_PREFIX;

const PS: &str = "ps -eo pid=,ppid=,ni=,tty=,comm=";

/// Add one process with its environment, cgroup path and argument vector.
fn process(probe: &mut FakeProbe, pid: u32, environ: &[&str], cgroup: &str, argv: &[&str]) {
    let vector = |values: &[&str]| {
        values
            .iter()
            .flat_map(|value| value.bytes().chain([0]))
            .collect::<Vec<_>>()
    };
    probe.file(format!("/proc/{pid}/environ"), 1, 0, vector(environ));
    let cgroup = format!("{CGROUP_V2_PREFIX}{cgroup}\n");
    probe.file(format!("/proc/{pid}/cgroup"), 2, 0, cgroup);
    probe.file(format!("/proc/{pid}/cmdline"), 3, 0, vector(argv));
}

fn signals(probe: &FakeProbe) -> Vec<(String, String)> {
    let check = config::Check::test(super::ID, 300);
    let observation = observe(&Context {
        check: &check,
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe,
        env: &Default::default(),
        home: std::path::Path::new("/fixture"),
        host: "fixture",
        roles: &Default::default(),
        prior: serde_json::Value::Null,
        now: 100,
        heartbeat_age: None,
    })
    .unwrap();
    assert!(observation.complete);
    observation
        .signals
        .into_iter()
        .map(|signal| (signal.subject, signal.summary))
        .collect()
}

#[test]
fn run_and_build_processes_at_nice_zero_are_reported_with_pid_run_and_command() {
    let mut probe = FakeProbe::default();
    let rows = "11 1 0 ? node\n12 1 0 ? rustc\n13 1 0 pts/1 codex\n14 1 0 ? cargo\n\
                15 16 0 ? claude\n16 1 0 ? python3\n17 1 10 ? node\n18 1 -1 ? node\n";
    probe.commands.insert(PS.into(), (0, rows.into()));
    process(
        &mut probe,
        11,
        &["PLANGRAPH_MCP_OWNER_RECORD=/fixture/runs/run-a/record.json"],
        "",
        &[],
    );
    process(
        &mut probe,
        12,
        &[],
        "/user.slice/agent-runs.slice/pg-run-b.scope",
        &[],
    );
    process(&mut probe, 13, &["PG_WRITER_RUN_ID=run-c"], "", &[]);
    process(
        &mut probe,
        14,
        &["PLANGRAPH_CARGO_TARGET_DIR=/fixture/target"],
        "/user.slice/app.slice/run-1.scope",
        &[],
    );
    process(&mut probe, 15, &[], "", &["claude"]);
    let supervisor = [
        "python3",
        "-c",
        "bootstrap",
        "/fixture/supervisor-d.stderr.log",
    ];
    process(&mut probe, 16, &[], "", &supervisor);
    for pid in [17, 18] {
        process(&mut probe, pid, &["PG_WRITER_RUN_ID=run-e"], "", &[]);
    }
    let found = signals(&probe);
    let expected = [
        ("build", "build stands at nice 0: cargo (pid 14)"),
        ("run-a", "run run-a stands at nice 0: node (pid 11)"),
        ("run-b", "run run-b stands at nice 0: rustc (pid 12)"),
        ("run-c", "run run-c stands at nice 0: codex (pid 13)"),
        (
            "supervisor-d",
            "run supervisor-d stands at nice 0: claude (pid 15), python3 (pid 16)",
        ),
    ];
    assert_eq!(
        found,
        expected.map(|(subject, summary)| (subject.to_owned(), summary.to_owned()))
    );
}

#[test]
fn keeper_spawner_and_interactive_sessions_are_silent() {
    let mut probe = FakeProbe::default();
    let rows = "21 1 0 ? plangraph\n22 1 0 ? pg-spawnd\n23 1 0 pts/0 claude\n\
                24 23 0 pts/0 cargo\n25 1 0 ? cargo\n26 1 0 ? tail\n27 1 0 ? tmux: server\n";
    probe.commands.insert(PS.into(), (0, rows.into()));
    let service = "/user.slice/app.slice/plangraph-keeper.service";
    process(
        &mut probe,
        21,
        &[],
        service,
        &["plangraph", "keeper-policy"],
    );
    process(&mut probe, 22, &[], "", &["pg-spawnd", "serve"]);
    process(&mut probe, 23, &[], "", &["claude"]);
    // The owner's shell may export the host's target: a terminal or login session stays silent.
    let target = &["PLANGRAPH_CARGO_TARGET_DIR=/fixture/target"];
    process(&mut probe, 24, target, "", &["cargo", "build"]);
    let session_scope = "/user.slice/session-3.scope";
    process(&mut probe, 25, target, session_scope, &["cargo", "build"]);
    process(
        &mut probe,
        26,
        &[],
        "",
        &["tail", "-f", "supervisor-d.stderr.log"],
    );
    assert_eq!(signals(&probe), []);
}
