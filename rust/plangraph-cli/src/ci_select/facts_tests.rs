use serde_json::json;

use super::{attempt_problems, part_cost, readiness, replay_problems, stable, write_cost};

/// Reject absent or malformed PR numbers before recording costs.
#[test]
fn ci_select_part_cost_requires_pr() {
    let temp = tempfile::tempdir().unwrap();
    let jobs = temp.path().join("jobs.json");
    let report = json!([{"name":"pytest","created_at":"2026-11-21T10:00:00Z","started_at":"2026-11-21T10:00:30Z","completed_at":"2026-11-21T10:01:00Z"}]);
    std::fs::write(&jobs, report.to_string()).unwrap();
    let mut args: Vec<_> = [
        "--jobs-json",
        jobs.to_str().unwrap(),
        "--head",
        "head",
        "--telemetry-dir",
        temp.path().to_str().unwrap(),
    ]
    .map(str::to_owned)
    .into();
    assert_eq!(super::record_cost(&args).unwrap_err(), "missing --pr");
    args.extend(["--pr".into(), "invalid".into()]);
    assert_eq!(super::record_cost(&args).unwrap_err(), "invalid --pr");
    assert!(!temp.path().join("part-cost.jsonl").exists());
}

/// Report only unacknowledged failures before the latest completed attempt.
#[test]
fn ci_select_attempt_readiness() {
    for (attempts, flakes, expected) in [
        (
            json!([]),
            json!([]),
            vec!["no completed attempt on this head"],
        ),
        (
            json!([{"attempt": 1, "conclusion": "success"}]),
            json!([]),
            vec![],
        ),
        (
            json!([{"attempt": 1, "conclusion": "cancelled"}]),
            json!([]),
            vec!["latest completed attempt 1 is cancelled"],
        ),
        (
            json!([{"attempt": 1, "conclusion": "failure"}, {"attempt": 2, "conclusion": null}]),
            json!([]),
            vec!["latest completed attempt 1 is failure"],
        ),
        (
            json!([{"attempt": 1, "conclusion": "failure"}, {"attempt": 2, "conclusion": "success"}]),
            json!([]),
            vec!["attempt 1 was failure and attempt 2 green: no flake disposition recorded"],
        ),
        (
            json!([{"attempt": 1, "conclusion": "failure"}, {"attempt": 2, "conclusion": "success"}]),
            json!([1]),
            vec![],
        ),
        (
            json!([{"attempt": 1, "run_id": 8, "conclusion": "failure"}, {"attempt": 1, "run_id": 9, "conclusion": "success"}]),
            json!([[8, 1]]),
            vec![],
        ),
    ] {
        assert_eq!(
            attempt_problems(&json!({"attempts": attempts, "flake_dispositions": flakes})),
            expected
        );
    }
    let mut facts = json!({"fast_checks": true, "entry_set": true, "attempts": [{"attempt": 1, "conclusion": "success"}]});
    assert!(readiness(&facts).is_empty());
    for (field, value, problem) in [
        (
            "fast_checks",
            false,
            "seconds-fast checks did not pass on this head",
        ),
        ("entry_set", false, "entry set did not pass on this head"),
        ("windows_required", true, "native Windows entry run missing"),
    ] {
        let mut failed = facts.clone();
        failed[field] = json!(value);
        assert_eq!(readiness(&failed), [problem]);
    }
    facts["windows_required"] = json!(true);
    facts["windows"] = json!(false);
    assert_eq!(readiness(&facts), ["native Windows entry run failed"]);
}

/// Require a matching receipt and five real pass or skip observations for each changed test.
#[test]
fn ci_select_replay_receipts_are_bound_to_the_inventory() {
    assert!(stable(&json!(vec!["pass"; 5])));
    assert!(stable(&json!(vec!["skip"; 5])));
    assert!(!stable(&json!(vec!["missing"; 5])));
    assert!(!stable(&json!(["pass", "skip", "pass", "pass", "pass"])));

    let inventory = json!({"python": ["tests/test_part.py"], "rust": []});
    let mut facts = json!({"replay_base": "base", "replay_head": "head", "replay_inventory": {"default": inventory}});
    assert_eq!(
        replay_problems(&facts),
        ["replay receipt default missing for base base and head head"]
    );
    facts["replay_receipts"] = json!({"default": {
        "base": "base", "head": "head", "environment": "default", "runs": 5,
        "inventory": inventory, "observations": {"tests/test_part.py::test_part": vec!["pass"; 5]}, "ok": true,
    }});
    assert!(replay_problems(&facts).is_empty());
    facts["replay_receipts"]["default"]["base"] = json!("other");
    facts["replay_receipts"]["default"]["observations"] = json!({});
    let problems = replay_problems(&facts);
    assert!(problems[0].contains("base differs"));
    assert!(problems[1].contains("five stable observations"));
}

/// Report queue, run and wall times and append complete rows to the telemetry journal.
#[test]
fn ci_select_part_cost_reports_and_appends() {
    let jobs = [
        json!({"name":"pytest","created_at":"2026-11-21T10:00:00Z","started_at":"2026-11-21T10:02:00Z","completed_at":"2026-11-21T10:12:00Z","labels":["ubuntu-24.04"]}),
        json!({"name":"rust","created_at":"2026-11-21T10:00:00Z","started_at":"2026-11-21T10:00:30Z","completed_at":"2026-11-21T10:05:30Z","labels":["self-hosted"]}),
    ];
    let record = part_cost(&jobs, 1088, "head").unwrap();
    assert_eq!(
        record,
        json!({
            "pr":1088,"head":"head","queue_seconds":150,"run_seconds":900,"wall_seconds":720,
            "jobs":[{"name":"pytest","queue_seconds":120,"run_seconds":600,"runner":"cold"},
                    {"name":"rust","queue_seconds":30,"run_seconds":300,"runner":"warm"}],
        })
    );
    let temp = tempfile::tempdir().unwrap();
    let journal = temp.path().join("telemetry/part-cost.jsonl");
    write_cost(&journal, &record).unwrap();
    write_cost(&journal, &json!({"pr":1089})).unwrap();
    let data = std::fs::read_to_string(journal).unwrap();
    assert_eq!(
        data.lines()
            .map(
                |line| serde_json::from_str::<serde_json::Value>(line).unwrap()["pr"]
                    .as_u64()
                    .unwrap()
            )
            .collect::<Vec<_>>(),
        [1088, 1089]
    );
}
