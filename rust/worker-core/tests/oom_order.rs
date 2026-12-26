//! The kill order under memory pressure: writers, reviews and builds go first, then the
//! sessions that direct them, and the Keeper last. A higher `oom_score_adj` dies earlier.
#![cfg(target_os = "linux")]

use pg_worker_core::priority::{self, Class};
use std::process::Command;

/// The one score a shipped unit file asks for.
fn unit_score(unit: &str) -> i32 {
    let scores: Vec<i32> = unit
        .lines()
        .filter_map(|line| line.strip_prefix("OOMScoreAdjust="))
        .map(|score| score.parse().unwrap())
        .collect();
    assert_eq!(scores.len(), 1, "{unit}");
    scores[0]
}

/// Sessions have no launch class; the daemon unit gives them their score.
#[test]
fn the_shipped_units_put_the_keeper_after_sessions_and_sessions_after_work() {
    let keeper = unit_score(include_str!(
        "../../../deploy/systemd/plangraph-keeper.service"
    ));
    let sessions = unit_score(include_str!(
        "../../../deploy/systemd/claude-daemon.service"
    ));
    let compiler = unit_score(include_str!(
        "../../../deploy/systemd/plangraph-sccache.service"
    ));
    assert!(
        keeper < sessions && sessions < priority::WORK_OOM_SCORE,
        "keeper {keeper}, sessions {sessions}"
    );
    assert_eq!(compiler, priority::WORK_OOM_SCORE);
}

/// Nothing here depends on the name of the program: a review run as `claude` is raised too.
#[test]
fn every_agent_and_build_process_tree_starts_with_the_work_score() {
    for class in [Class::AGENT, Class::BUILD] {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "cat /proc/self/oom_score_adj; sh -c 'cat /proc/self/oom_score_adj'",
        ]);
        priority::apply(&mut command, class);
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let scores: Vec<i32> = String::from_utf8(output.stdout)
            .unwrap()
            .split_whitespace()
            .map(|score| score.parse().unwrap())
            .collect();
        assert_eq!(scores.len(), 2);
        assert!(
            scores
                .iter()
                .all(|score| *score >= priority::WORK_OOM_SCORE),
            "{class:?} {scores:?}"
        );
        let unit = priority::unit_properties(class);
        assert!(
            unit.windows(2)
                .any(|pair| pair[0] == "-p" && pair[1].starts_with("OOMScoreAdjust=")),
            "{unit:?}"
        );
    }
}
