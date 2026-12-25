use super::detached_fixture;
use std::{fs, process::Command};

#[test]
/// A foreground run starts at agent priority; a unit inherits nothing and names it.
fn hand_runs_start_at_agent_priority() {
    let fixture = detached_fixture();
    fixture.executable("codex", "exit 0");
    let own = Command::new("nice").output().unwrap().stdout;
    let own: i32 = String::from_utf8(own).unwrap().trim().parse().unwrap();
    let expected = own.max(10);
    let reviewer = fixture.executable(
        "claude",
        r#"/usr/bin/cut -d' ' -f19 /proc/self/stat > "$HOME/nice""#,
    );
    fixture.executable("systemd-run", r#"printf '%s\n' "$@" > "$HOME/unit-args""#);
    for flags in [
        &["--review"][..],
        &[
            "--unit",
            "fixture",
            "--result",
            "result",
            "--review-output",
            "out",
        ],
    ] {
        let output = fixture
            .command(None)
            .env("PLANGRAPH_SPAWN_STATE", fixture.root.path().join("spawner"))
            .args(flags)
            .arg("--")
            .arg(&reviewer)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    let nice = fs::read_to_string(fixture.root.path().join("nice")).unwrap();
    assert_eq!(nice.trim(), expected.to_string());
    let unit = fs::read_to_string(fixture.root.path().join("unit-args")).unwrap();
    let unit: Vec<_> = unit.lines().collect();
    let io = Command::new("ionice")
        .arg("-p")
        .arg(std::process::id().to_string())
        .output()
        .unwrap();
    let io = if io.stdout.starts_with(b"idle") {
        "idle"
    } else {
        "best-effort"
    };
    let io = format!("IOSchedulingClass={io}");
    let nice = format!("Nice={expected}");
    // A run keeps a score of its own that is already higher than the work score.
    let score: i32 = fs::read_to_string("/proc/self/oom_score_adj")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let score = format!(
        "OOMScoreAdjust={}",
        score.max(pg_worker_core::priority::WORK_OOM_SCORE)
    );
    for property in [
        nice.as_str(),
        io.as_str(),
        "IOSchedulingPriority=7",
        score.as_str(),
    ] {
        assert!(unit.windows(2).any(|w| w == ["-p", property]), "{unit:?}");
    }
}
