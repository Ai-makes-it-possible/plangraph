use super::*;
use crate::oversight::probe_fake::FakeProbe;

const ACCESS: &str = "journalctl --system -q -n 1 _PID=1";
const KILLS: &str = "journalctl -q --no-pager -o short-unix --since=-1h _TRANSPORT=kernel + _SYSTEMD_UNIT=earlyoom.service";

/// One kernel kill line with the cgroup line that the kernel prints before it.
fn kernel(pid: u32, name: &str, adj: i32, cgroup: &str) -> String {
    format!(
        "1800000000.100 box kernel: oom-kill:constraint=CONSTRAINT_NONE,global_oom,task_memcg={cgroup},task={name},pid={pid},uid=1000\n\
         1800000000.101 box kernel: Out of memory: Killed process {pid} ({name}) total-vm:100kB, anon-rss:50kB, UID:1000 pgtables:1kB oom_score_adj:{adj}\n"
    )
}

fn probe(journal: &str) -> FakeProbe {
    let mut probe = FakeProbe::default();
    probe
        .commands
        .insert(ACCESS.into(), (0, "started\n".into()));
    probe.commands.insert(KILLS.into(), (0, journal.into()));
    probe
}

fn classes(journal: &str) -> Vec<(u32, &'static str)> {
    read(&probe(journal), &[])
        .unwrap()
        .iter()
        .map(|kill| (kill.pid, kill.class))
        .collect()
}

#[test]
fn each_kernel_kill_names_its_process_class() {
    let service = "/user.slice/app.slice/opencode.service";
    let scope = "/user.slice/session-1.scope";
    let journal = [
        kernel(1, "rustc", 500, scope),
        kernel(2, "cc", 200, "/app.slice/plangraph-sccache.service"),
        kernel(3, "node", 500, scope),
        kernel(4, "node", 200, service),
        kernel(5, "claude", 500, scope),
        kernel(6, "claude", 200, "/app.slice/claude-daemon.service"),
        kernel(7, "2.1.42", 100, scope),
        kernel(8, "plangraph-keepe", 0, scope),
        kernel(9, "postgres", 0, scope),
    ]
    .concat();
    assert_eq!(
        classes(&journal),
        [
            (1, "build"),
            (2, "build"),
            (3, "writer-or-review"),
            (4, "writer-or-review"),
            (5, "writer-or-review"),
            (6, "orchestration"),
            (7, "orchestration"),
            (8, "keeper"),
            (9, "other"),
        ]
    );
}

#[test]
fn an_earlyoom_kill_is_counted_once_and_a_claude_name_without_a_score_stays_open() {
    let journal = "\
1800000000.000 box earlyoom[7]: mem avail: 100 of 1000 MiB (10.00%), swap free: 0 of 0 MiB\n\
1800000001.000 box earlyoom[7]: sending SIGTERM to process 11 uid 1000 \"opencode\": oom_score 900, VmRSS 100 MiB\n\
1800000002.000 box earlyoom[7]: sending SIGKILL to process 11 uid 1000 \"opencode\": oom_score 900, VmRSS 90 MiB\n\
1800000003.000 box earlyoom[7]: sending SIGTERM to process 12 uid 1000 \"claude\": badness 900, VmRSS 100 MiB\n\
1800000004.000 box kernel: unrelated line about process 13\n";
    let kills = read(&probe(journal), &[]).unwrap();
    assert_eq!(
        kills
            .iter()
            .map(|k| (k.pid, k.process.as_str(), k.class, k.by, k.at))
            .collect::<Vec<_>>(),
        [
            (
                11,
                "opencode",
                "writer-or-review",
                "earlyoom",
                1_800_000_001
            ),
            (12, "claude", "session", "earlyoom", 1_800_000_003),
        ]
    );
}

#[test]
fn a_journal_that_cannot_be_read_is_not_a_journal_without_kills() {
    // Without the group that may read the system journal, journalctl answers with nothing.
    let mut blind = probe("");
    blind.commands.insert(ACCESS.into(), (0, String::new()));
    assert!(read(&blind, &[]).is_err());
    let mut failed = probe("");
    failed.commands.insert(KILLS.into(), (1, String::new()));
    assert!(read(&failed, &[]).is_err());
    assert!(read(&FakeProbe::default(), &[]).is_err());
    assert!(read(&probe(""), &[]).unwrap().is_empty());
}

#[test]
fn the_host_row_names_the_class_of_each_kill_and_an_unknown_host_stays_unknown() {
    let journal = [
        kernel(21, "rustc", 500, "/a.scope"),
        kernel(22, "node", 500, "/a.scope"),
    ]
    .concat();
    let row = |host: &str| Host {
        host: host.into(),
        route: Ok(if host == "box" {
            Vec::new()
        } else {
            vec!["ssh".into(), host.into()]
        }),
    };
    let found = collect(&probe(&journal), &[row("box"), row("far")]);
    assert_eq!(found.kills["box"].as_ref().unwrap().len(), 2);
    assert!(found.kills["far"].is_none());
    assert_eq!(found.unknown, ["far"]);
    let row = serde_json::to_value(&found.kills).unwrap();
    assert_eq!(row["box"][0]["class"], "build");
    assert_eq!(row["box"][0]["process"], "rustc");
    assert_eq!(row["box"][1]["class"], "writer-or-review");
    assert_eq!(found.signals.len(), 1);
    assert_eq!(found.signals[0].subject, "box");
    assert_eq!(found.signals[0].key.as_deref(), Some("killed"));
    for text in ["build rustc (21)", "writer-or-review node (22)"] {
        assert!(
            found.signals[0].summary.contains(text),
            "{}",
            found.signals[0].summary
        );
    }
}
