use super::*;
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::probe::Probe;
use crate::oversight::probe_fake::FakeProbe;
use serde_json::{json, Value};
use std::collections::BTreeSet;

const NOW: i64 = 1_700_000_000;
const HOUR: i64 = 3600;

#[derive(Default)]
struct Keeper {
    items: Vec<Value>,
    posted: Vec<(String, String)>,
    down: bool,
}

impl Incidents for Keeper {
    fn items(&mut self) -> Result<Vec<Value>, String> {
        Ok(self.items.clone())
    }

    fn incident(&mut self, key: &str, text: &str) -> Result<(), String> {
        if self.down {
            return Err("keeper away".into());
        }
        let item = self.items.iter_mut().find(|item| item["key"] == key);
        if item.as_ref().is_some_and(|item| item["state"] == "done") {
            return Err("item is done".into());
        }
        self.posted.push((key.into(), text.into()));
        let item = item.ok_or("unknown item")?;
        match &mut item["incidents"] {
            Value::Array(rows) => rows.push(json!({ "text": text })),
            other => *other = json!([{ "text": text }]),
        }
        Ok(())
    }
}

/// A host whose spawner refused every review run of the last thirty hours.
fn host(runs: &[(i64, &str)]) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".local/state/plangraph/runs");
    std::fs::create_dir_all(&root).unwrap();
    for (index, (at, status)) in runs.iter().enumerate() {
        record(&root, index, *at, status);
    }
    home
}

fn record(root: &std::path::Path, index: usize, at: i64, status: &str) {
    let dir = root.join(format!("run-{index}"));
    std::fs::create_dir_all(&dir).unwrap();
    let row = json!({"run_id": format!("run-{index}"), "role":"review", "status":status,
        "reason": (status != "completed").then_some("no_review_leg: all legs refused"),
        "ended": at, "chosen_leg": {"id":"leg-a"}});
    std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
}

fn refused(now: i64) -> Vec<(i64, &'static str)> {
    (0..=30)
        .map(|hour| (now - hour * HOUR, "refused"))
        .collect()
}

fn pass(home: &std::path::Path, keeper: &mut Keeper, prior: Value, now: i64) -> Observation {
    observe(home, keeper, prior, now, FakeProbe::default())
}

/// A pass whose probe serves the feeder's event file.
fn pass_with_files(home: &std::path::Path, keeper: &mut Keeper, now: i64) -> Observation {
    let mut probe = FakeProbe::default();
    let path = home.join(".local/state/plangraph/feeder/events.jsonl");
    probe.file(&path, 1, now, std::fs::read(&path).unwrap());
    observe(home, keeper, Value::Null, now, probe)
}

fn observe(
    home: &std::path::Path,
    keeper: &mut Keeper,
    prior: Value,
    now: i64,
    probe: FakeProbe,
) -> Observation {
    let config = Config::parse(BUILTIN).unwrap();
    let check = config.check.iter().find(|row| row.id == ID).unwrap();
    let env = Default::default();
    let roles = BTreeSet::new();
    let ctx = Context {
        check,
        config: &config,
        probe: &probe as &dyn Probe,
        env: &env,
        home,
        host: "build",
        roles: &roles,
        prior,
        now,
        heartbeat_age: None,
    };
    evaluate_with(&ctx, keeper, Default::default()).unwrap()
}

fn owner() -> Value {
    json!({"key":"plangraph:FIX-REVIEWS", "state":"open",
        "description":"Friction-Signature: failed systemd unit spawner:review"})
}

#[test]
fn a_day_of_refusals_opens_one_incident_and_a_success_ends_it() {
    let home = host(&refused(NOW));
    let mut keeper = Keeper {
        items: vec![owner()],
        ..Default::default()
    };
    let first = pass(home.path(), &mut keeper, Value::Null, NOW);
    assert_eq!(first.signals.len(), 1, "{:?}", first.blind);
    let signal = &first.signals[0];
    assert_eq!(signal.evidence["unit"], "spawner:review");
    assert_eq!(signal.evidence["host"], "build");
    assert_eq!(signal.evidence["cause"], "result refused");
    assert_eq!(signal.window_count, Some(24));
    assert_eq!(keeper.posted.len(), 1);
    let (key, text) = &keeper.posted[0];
    assert_eq!(key, "plangraph:FIX-REVIEWS");
    for part in ["spawner:review", "build", "result refused", "24"] {
        assert!(text.contains(part), "{part}: {text}");
    }

    // A second day of the same failure, also after the check lost its own state.
    let later = NOW + 24 * HOUR;
    let root = home.path().join(".local/state/plangraph/runs");
    for hour in 1..=24 {
        record(&root, 100 + hour, NOW + hour as i64 * HOUR, "refused");
    }
    let second = pass(home.path(), &mut keeper, first.data.clone(), later);
    assert_eq!(second.signals.len(), 1);
    assert_eq!(second.signals[0].subject, signal.subject);
    pass(home.path(), &mut keeper, Value::Null, later);
    assert_eq!(keeper.posted.len(), 1);

    record(&root, 200, later + 60, "completed");
    let ended = pass(home.path(), &mut keeper, second.data, later + 120);
    assert!(ended.signals.is_empty() && ended.blind.is_none());
    assert_eq!(keeper.posted.len(), 2);
    assert!(keeper.posted[1].1.starts_with("Always failing ended "));
    assert_eq!(ended.data, json!({}));
}

#[test]
fn few_young_or_interrupted_failures_open_nothing() {
    let few: Vec<_> = vec![
        (NOW - 30 * HOUR, "refused"),
        (NOW - 2 * HOUR, "refused"),
        (NOW - HOUR, "refused"),
        (NOW, "refused"),
    ];
    let young: Vec<_> = (0..10).map(|hour| (NOW - hour * HOUR, "refused")).collect();
    let mut interrupted = refused(NOW);
    interrupted.push((NOW - 5 * HOUR - 1, "completed"));
    for runs in [few, young, interrupted] {
        let home = host(&runs);
        let mut keeper = Keeper::default();
        let seen = pass(home.path(), &mut keeper, Value::Null, NOW);
        assert!(seen.signals.is_empty(), "{runs:?}");
    }
}

#[test]
fn a_group_without_an_owner_is_a_finding_and_never_a_new_item() {
    let home = host(&refused(NOW));
    let mut keeper = Keeper {
        items: vec![json!({"key":"plangraph:OTHER", "state":"open"})],
        ..Default::default()
    };
    let seen = pass(home.path(), &mut keeper, Value::Null, NOW);
    assert_eq!(seen.signals.len(), 1);
    assert!(keeper.posted.is_empty());
}

#[test]
fn a_stopped_unit_opens_nothing() {
    let runs: Vec<_> = (0..=30)
        .map(|hour| Run::failed("pg-x.service", NOW - hour * HOUR, "boom"))
        .collect();
    let stopped = BTreeSet::from(["pg-x.service".to_owned()]);
    assert!(advance(Default::default(), &runs, &stopped, NOW).is_empty());
    assert_eq!(
        advance(Default::default(), &runs, &Default::default(), NOW).len(),
        1
    );
}

#[test]
fn a_dry_run_counts_for_nothing_and_a_damaged_record_is_named() {
    let home = host(&[]);
    let root = home.path().join(".local/state/plangraph/runs");
    for hour in 0..=30 {
        let dir = root.join(format!("run-dry-{hour}"));
        std::fs::create_dir_all(&dir).unwrap();
        let row = json!({"run_id": format!("dry-{hour}"), "role":"review", "status":"refused",
            "dry_run":true, "ended": NOW - hour * HOUR});
        std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
    }
    let dry = pass(home.path(), &mut Keeper::default(), Value::Null, NOW);
    assert_eq!((dry.signals.len(), dry.blind), (0, None));
    let dir = root.join("run-damaged");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("record.json"), "{").unwrap();
    let mut keeper = Keeper::default();
    let seen = pass(home.path(), &mut keeper, Value::Null, NOW);
    assert!(seen.signals.is_empty());
    assert!(seen.blind.unwrap().contains("unreadable"));
}

/// Some refusals are recorded without an end: each is a run, dated by its start.
#[test]
fn a_refusal_without_an_end_counts_from_its_start() {
    let home = host(&[]);
    let root = home.path().join(".local/state/plangraph/runs");
    for hour in 0..=30 {
        let dir = root.join(format!("run-{hour}"));
        std::fs::create_dir_all(&dir).unwrap();
        let row = json!({"run_id": format!("{hour}"), "role":"review", "status":"refused",
            "started": NOW - hour * HOUR, "ended": null});
        std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
    }
    let seen = pass(home.path(), &mut Keeper::default(), Value::Null, NOW);
    assert_eq!(seen.blind, None);
    assert_eq!(seen.signals.len(), 1);
    assert_eq!(seen.signals[0].window_count, Some(24));
}

#[test]
fn every_cause_of_a_failing_unit_reaches_its_own_group_and_a_rare_streak_counts() {
    let mut runs: Vec<_> = [31, 3, 2]
        .map(|hour| Run::failed("route:a", NOW - hour * HOUR, "store_locked"))
        .into();
    runs.push(Run::failed("route:a", NOW - HOUR, "no_quota"));
    runs.push(Run::failed("route:a", NOW, "store_locked"));
    // The role answers for one cause only, so the route keeps the other.
    for run in &mut runs {
        run.also = Some("spawner:review".into());
    }
    for hour in [30, 3, 2, 1, 0] {
        runs.push(Run::failed(
            "spawner:review",
            NOW - hour * HOUR,
            "store_locked",
        ));
    }
    let groups = advance(Default::default(), &runs, &Default::default(), NOW);
    let mut found: Vec<_> = groups
        .values()
        .map(|group| (group.unit.as_str(), group.cause.as_str(), group.count))
        .collect();
    found.sort();
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!((found[0].0, found[0].2), ("route:a", 1), "{found:?}");
    assert_eq!((found[1].0, found[1].2), ("spawner:review", 4), "{found:?}");
}

#[test]
fn a_record_that_cannot_be_read_opens_nothing() {
    let home = host(&refused(NOW));
    let dir = home.path().join(".local/state/plangraph/runs/run-hidden");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("record.json"), "{").unwrap();
    let mut keeper = Keeper {
        items: vec![owner()],
        ..Default::default()
    };
    let seen = pass(home.path(), &mut keeper, Value::Null, NOW);
    assert!(seen.signals.is_empty() && keeper.posted.is_empty());
    assert!(seen.blind.unwrap().contains("unreadable"));
}

#[test]
fn no_opening_or_end_is_lost_to_an_away_keeper_a_lost_state_or_a_done_item() {
    let home = host(&refused(NOW));
    let root = home.path().join(".local/state/plangraph/runs");
    let mut keeper = Keeper {
        items: vec![owner()],
        down: true,
        ..Default::default()
    };
    let first = pass(home.path(), &mut keeper, Value::Null, NOW);
    assert!(first.blind.is_some() && keeper.posted.is_empty());
    record(&root, 100, NOW + 60, "completed");
    // The end arrives while the Keeper is still away, then the Keeper returns.
    let held = pass(home.path(), &mut keeper, first.data, NOW + 120);
    keeper.down = false;
    let sent = pass(home.path(), &mut keeper, held.data, NOW + 180);
    assert_eq!(keeper.posted.len(), 2, "{:?}", sent.blind);
    assert!(keeper.posted[1].1.starts_with("Always failing ended "));
    assert_eq!(sent.data, json!({}));

    // The runner ended before it kept its state, and a success came first.
    let opening = keeper.posted[0].1.clone();
    keeper.items[0]["incidents"] = json!([{ "text": opening }]);
    pass(home.path(), &mut keeper, Value::Null, NOW + 240);
    assert_eq!(keeper.posted.len(), 3);
    assert!(keeper.posted[2].1.starts_with("Always failing ended "));

    // A done item takes no note, and the check does not try for ever.
    let home = host(&refused(NOW));
    let root = home.path().join(".local/state/plangraph/runs");
    let mut keeper = Keeper {
        items: vec![owner()],
        ..Default::default()
    };
    let first = pass(home.path(), &mut keeper, Value::Null, NOW);
    keeper.items[0]["state"] = json!("done");
    record(&root, 100, NOW + 60, "completed");
    let ended = pass(home.path(), &mut keeper, first.data, NOW + 120);
    assert_eq!((ended.blind, ended.data), (None, json!({})));
    assert_eq!(keeper.posted.len(), 1);
}

/// Every run failed over from leg a to leg b: a's route keeps failing although the role works.
#[test]
fn a_leg_that_only_ever_fails_over_is_named() {
    let home = host(&[]);
    let root = home.path().join(".local/state/plangraph/runs");
    for hour in 0..=30 {
        let dir = root.join(format!("run-{hour}"));
        std::fs::create_dir_all(&dir).unwrap();
        let row = json!({"run_id": format!("{hour}"), "role":"review", "status":"completed",
            "ended": NOW - hour * HOUR, "chosen_leg": {"id":"leg-b"}, "attempts": [
                {"leg":{"id":"leg-a"}, "status":"failed", "skip_reason":"no_credit: spent"},
                {"leg":{"id":"leg-b"}, "status":"completed"}]});
        std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
    }
    let seen = pass(home.path(), &mut Keeper::default(), Value::Null, NOW);
    let units: Vec<_> = seen
        .signals
        .iter()
        .map(|signal| (&signal.evidence["unit"], &signal.evidence["cause"]))
        .collect();
    assert_eq!(units, [(&json!("route:leg-a"), &json!("result failed"))]);
}

/// Live feeder events: its own limits are its work, another refusal is a lasting failure.
#[test]
fn a_day_of_feeder_events_opens_one_incident_for_the_feeder_service() {
    let events = |reason: &str| {
        (0..=30)
            .rev()
            .map(|hour| {
                let at = chrono::DateTime::from_timestamp(NOW - hour * HOUR, 0).unwrap();
                format!(
                    "{}\n",
                    json!({"at":at.to_rfc3339(), "decision":"refused", "reason":reason,
                        "refusals":[reason], "capacity":{"running_writers":2}, "dry_run":false})
                )
            })
            .collect::<String>()
    };
    for (reason, open) in [("max_writers", 0), ("keeper_principal:x:none", 1)] {
        let home = host(&[]);
        let dir = home.path().join(".local/state/plangraph/feeder");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("events.jsonl"), events(reason)).unwrap();
        let seen = pass_with_files(home.path(), &mut Keeper::default(), NOW);
        assert_eq!(seen.signals.len(), open, "{reason}: {:?}", seen.blind);
        if let Some(signal) = seen.signals.first() {
            assert_eq!(signal.evidence["unit"], "pg-feeder.service");
        }
    }
}

#[test]
fn a_clean_exit_that_reports_a_refusal_or_no_effect_is_a_failure() {
    let cause = |row: Value| records::reported(&row);
    assert_eq!(
        cause(json!({"alarm":true,"freed_bytes":0,"error":null})),
        Some("alarm without effect")
    );
    assert_eq!(
        cause(json!({"alarm":true,"freed_bytes":7,"error":null})),
        None
    );
    assert_eq!(
        cause(json!({"error":"publish refused"})),
        Some("reported an error")
    );
    assert_eq!(
        cause(json!({"decision":"refused","reason":"no_item"})),
        Some("reported a refusal")
    );
    let routine =
        json!({"decision":"refused","reason":"ram","refusals":["ram"],"routine_reasons":["ram"]});
    assert_eq!(cause(routine), None);
    assert_eq!(
        cause(json!({"error":true,"reason":"x","dry_run":true})),
        None
    );
}

/// A review leg that ends without a verdict is no success of its route, whether another leg
/// follows it or the run ends there.
#[test]
fn a_review_without_a_verdict_is_a_failure_of_its_leg() {
    let tried = |legs: &[&str], status: &str| {
        let home = host(&[]);
        let root = home.path().join(".local/state/plangraph/runs");
        let attempts: Vec<_> = legs
            .iter()
            .map(|leg| json!({"leg":{"id":leg}, "status":"completed"}))
            .collect();
        for hour in 0..=30 {
            let dir = root.join(format!("run-{hour}"));
            std::fs::create_dir_all(&dir).unwrap();
            let row = json!({"run_id": format!("{hour}"), "role":"review", "status":status,
                "ended": NOW - hour * HOUR, "attempts": attempts});
            std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
        }
        let seen = pass(home.path(), &mut Keeper::default(), Value::Null, NOW);
        let mut units: Vec<_> = seen
            .signals
            .iter()
            .filter_map(|signal| signal.evidence["unit"].as_str())
            .filter(|unit| unit.starts_with("route:"))
            .map(str::to_owned)
            .collect();
        units.sort();
        units
    };
    assert_eq!(tried(&["leg-a", "leg-b"], "completed"), ["route:leg-a"]);
    assert_eq!(tried(&["leg-a"], "completed"), Vec::<String>::new());
    assert_eq!(tried(&["leg-a"], "failed"), ["route:leg-a"]);
    assert_eq!(tried(&["leg-a"], "cancelled"), Vec::<String>::new());
}

/// A cancel that lands after a review gave no verdict does not clear the failure of its leg.
#[test]
fn a_late_cancel_keeps_a_recorded_missing_verdict() {
    let home = host(&[]);
    let root = home.path().join(".local/state/plangraph/runs");
    for hour in 0..=30 {
        let dir = root.join(format!("run-{hour}"));
        std::fs::create_dir_all(&dir).unwrap();
        let row = json!({"run_id": format!("{hour}"), "role":"review", "status":"cancelled",
            "review_status":"no_verdict", "ended": NOW - hour * HOUR,
            "attempts": [{"leg":{"id":"leg-a"}, "status":"completed"}]});
        std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
    }
    let seen = pass(home.path(), &mut Keeper::default(), Value::Null, NOW);
    let found: Vec<_> = seen
        .signals
        .iter()
        .map(|signal| (&signal.evidence["unit"], &signal.evidence["cause"]))
        .collect();
    assert_eq!(found, [(&json!("route:leg-a"), &json!("no_verdict"))]);
}

/// The recorded reason of a run may be a line of its child: no finding or incident repeats it.
#[test]
fn a_recorded_reason_reaches_no_finding_and_no_incident() {
    let home = host(&refused(NOW));
    let mut keeper = Keeper {
        items: vec![owner()],
        ..Keeper::default()
    };
    let seen = pass(home.path(), &mut keeper, Value::Null, NOW);
    let published = format!("{:?} {} {:?}", seen.signals, seen.data, keeper.posted);
    assert_eq!(keeper.posted.len(), 1);
    assert!(!published.contains("all legs refused"), "{published}");
    assert!(!published.contains("no_review_leg"), "{published}");
}

/// An item that declares a refusal code owns the incident, and nothing repeats the code.
#[test]
fn a_declared_refusal_code_picks_the_owner() {
    let home = host(&refused(NOW));
    let mut keeper = Keeper {
        items: vec![json!({"key":"plangraph:FIX-LEGS", "state":"open",
            "description":"Friction-Signature: no_review_leg"})],
        ..Keeper::default()
    };
    let seen = pass(home.path(), &mut keeper, Value::Null, NOW);
    assert_eq!(keeper.posted.len(), 1);
    assert_eq!(keeper.posted[0].0, "plangraph:FIX-LEGS");
    let published = format!("{:?} {} {:?}", seen.signals, seen.data, keeper.posted);
    assert!(!published.contains("no_review_leg"), "{published}");
}

/// A run records an exit code that its leg lacks: the failure is still one finding.
#[test]
fn an_exit_code_on_the_run_alone_opens_one_finding() {
    let home = host(&[]);
    let root = home.path().join(".local/state/plangraph/runs");
    for hour in 0..=30 {
        let dir = root.join(format!("run-{hour}"));
        std::fs::create_dir_all(&dir).unwrap();
        let row = json!({"run_id": format!("{hour}"), "role":"implement", "status":"failed",
            "exit_code":1, "ended": NOW - hour * HOUR,
            "attempts": [{"leg":{"id":"leg-a"}, "status":"failed"}]});
        std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
    }
    let seen = pass(home.path(), &mut Keeper::default(), Value::Null, NOW);
    let found: Vec<_> = seen
        .signals
        .iter()
        .map(|signal| (&signal.evidence["unit"], &signal.evidence["cause"]))
        .collect();
    assert_eq!(
        found,
        [(
            &json!("spawner:implement"),
            &json!("result failed, exit code 1")
        )]
    );
}

/// A pipe in place of a record is named as unreadable and never opened.
#[cfg(unix)]
#[test]
fn a_pipe_in_place_of_a_record_does_not_hang_the_check() {
    let home = host(&refused(NOW));
    let dir = home.path().join(".local/state/plangraph/runs/pipe");
    std::fs::create_dir_all(&dir).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(dir.join("record.json"))
        .status();
    assert!(made.unwrap().success());
    let path = home.path().to_owned();
    let (done, seen) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let seen = observe(
            &path,
            &mut Keeper::default(),
            Value::Null,
            NOW,
            FakeProbe::default(),
        );
        let _ = done.send(seen.blind);
    });
    let blind = seen.recv_timeout(std::time::Duration::from_secs(20));
    assert!(blind.expect("the check hangs on the pipe").is_some());
}

/// A cause whose runs all left the window is not counted as if they were still there.
#[test]
fn an_open_group_drops_its_count_when_its_cause_is_gone() {
    let runs = |cause: &str, from: i64| -> Vec<Run> {
        (0..=30)
            .map(|hour| Run::failed("pg-x.service", from - hour * HOUR, cause))
            .collect()
    };
    let open = advance(
        Default::default(),
        &runs("boom", NOW),
        &Default::default(),
        NOW,
    );
    let later = NOW + 40 * HOUR;
    let groups = advance(open, &runs("bang", later), &Default::default(), later);
    let old = groups.values().find(|group| group.cause == "boom").unwrap();
    assert_eq!(old.count, 0);
}

/// A pause of over a day leaves no run to count, as long as every record was read.
#[test]
fn a_unit_that_paused_for_a_day_reports_no_runs() {
    let home = host(&refused(NOW));
    let first = pass(home.path(), &mut Keeper::default(), Value::Null, NOW);
    let later = NOW + 40 * HOUR;
    let seen = pass(home.path(), &mut Keeper::default(), first.data, later);
    assert!(seen.blind.is_none(), "{:?}", seen.blind);
    assert!(!seen.signals.is_empty());
    for signal in &seen.signals {
        assert_eq!(signal.evidence["count"], 0);
    }
}

/// The production reader takes records older than the day, so a unit that runs rarely is proven.
#[test]
fn a_record_from_before_the_window_proves_a_rare_streak() {
    let runs = [40, 3, 2, 1, 0].map(|hour| (NOW - hour * HOUR, "refused"));
    let home = host(&runs);
    let seen = pass(home.path(), &mut Keeper::default(), Value::Null, NOW);
    assert!(!seen.signals.is_empty());
}

#[test]
fn two_causes_of_one_unit_get_two_groups() {
    let runs: Vec<_> = (0..=30)
        .map(|hour| {
            let cause = ["boom", "bang"][hour as usize % 2];
            Run::failed("pg-x.service", NOW - hour * HOUR, cause)
        })
        .collect();
    let groups = advance(Default::default(), &runs, &Default::default(), NOW);
    assert_eq!(groups.len(), 2);
}
