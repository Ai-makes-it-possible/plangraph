use super::*;
use crate::keeper_policy::refresh_preview::release::coverage;
use pg_worker_core::run::chain_record::{Common, Item, Landing, SCHEMA};
use std::time::{Duration, Instant};

const RUN: &str = "run-watch";

/// An exact controller-owned merge for one synthetic item.
fn selected(merge: &str, start: DateTime<Utc>) -> Receipt<LandingQueue> {
    Receipt {
        common: Common {
            schema: SCHEMA,
            batch_id: "fixture".into(),
            writer_run_id: RUN.into(),
            repository: "fixture/plangraph".into(),
            items: vec![Item {
                key: "plangraph:WATCH".into(),
                revision: "rev1".into(),
            }],
            time: start,
            attempt: 1,
            state: "merged".into(),
            reason: None,
        },
        detail: LandingQueue {
            landing: Landing {
                number: 1,
                reviewed_head: "d".repeat(40),
                merge_run_id: Some("run-merge".into()),
                merge_commit: Some(merge.into()),
                merge_time: Some(start),
                since: start,
            },
        },
    }
}

/// Decode the same release ancestry used by the scheduled apply.
fn ready(merge: &str, activation: &str, unit: serde_json::Value) -> Coverage {
    coverage(
        &serde_json::from_value(json!({merge: [[], null]})).unwrap(),
        BTreeMap::from([
            (
                "first".into(),
                Some(json!({"revision":merge,"activation":activation,
                "binaries":{"pg-spawnd":"fixture"},"unit_health":{"fixture.service":unit}})),
            ),
            (
                "second".into(),
                Some(json!({"revision":merge,"activation":activation,
                "binaries":{"pg-spawnd":"fixture"},"unit_health":{"fixture.service":unit}})),
            ),
        ]),
        Instant::now() + Duration::from_secs(1),
    )
}

/// Drive the stored reducer without supplying any production landing authority.
fn sample_at(
    state: &Path,
    queue: &Receipt<LandingQueue>,
    goals: &Goals,
    releases: &Coverage,
    now: DateTime<Utc>,
) -> Receipt<Install> {
    observe(state, RUN, Some(queue), Ok(goals.clone()), releases, now)
        .unwrap()
        .unwrap()
}

/// Two healthy samples separated by an outage prove no watch, even across a controller restart.
#[test]
fn close_install_watch_does_not_credit_an_unsampled_interval() {
    let state = tempfile::tempdir().unwrap();
    let merge = "a".repeat(40);
    let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let row = selected(&merge, start);
    chain_record::write(state.path(), &row).unwrap();
    let goals = BTreeMap::from([("first".into(), BTreeSet::from(["fixture.service".into()]))]);
    let tick = |minute, boot| {
        sample_at(
            state.path(),
            &row,
            &goals,
            &ready(
                &merge,
                boot,
                json!({"current":true,"run":"proven","activation_proven":true}),
            ),
            start + TimeDelta::minutes(minute),
        )
    };
    tick(0, "before");
    let resumed = tick(180, "before");
    assert_eq!(resumed.common.state, "pending");
    assert_eq!(
        resumed.detail.entries[0].watch_start,
        start + TimeDelta::hours(3)
    );
    for minute in (190..300).step_by(10) {
        assert_eq!(tick(minute, "before").common.state, "pending");
    }
    let green = tick(300, "before");
    assert_eq!(green.common.state, "installed");
    assert_eq!(tick(300, "before"), green);
    assert_eq!(tick(310, "after").common.state, "pending");
}

/// Verified activation failures remain visible while the other hosts still advance.
#[test]
fn close_install_watch_resumes_and_distinguishes_failure_from_missing() {
    let state = tempfile::tempdir().unwrap();
    let merge = "a".repeat(40);
    let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let row = selected(&merge, start);
    chain_record::write(state.path(), &row).unwrap();
    let goals = ["first", "second"]
        .into_iter()
        .map(|host| (host.into(), BTreeSet::from(["fixture.service".into()])))
        .collect();
    let tick = |minute, coverage: &Coverage| {
        sample_at(
            state.path(),
            &row,
            &goals,
            coverage,
            start + TimeDelta::minutes(minute),
        )
    };
    let stale = ready(
        &merge,
        "first-boot",
        json!({"current":false,"failed":true,"activation_failed":true}),
    );
    assert_eq!(
        tick(0, &stale).detail.entries[0].answers["fixture.service"],
        GoalAnswer::Unclear
    );
    let mut failed = ready(
        &merge,
        "first-boot",
        json!({"current":true,"failed":true,"run":"pending","activation_failed":true}),
    );
    failed.insert("second".into(), None);
    let first = tick(10, &failed);
    assert_eq!(first.common.state, "failed");
    assert_eq!(
        first.detail.entries[0].watch_end,
        first.detail.entries[0].watch_start
    );
    let mut next = ready(
        &merge,
        "replacement",
        json!({"current":true,"failed":true,"activation_failed":true}),
    );
    next.insert("first".into(), None);
    let second = tick(20, &next);
    assert!(second.common.reason.as_ref().unwrap().contains("first:"));
    assert!(second.common.reason.as_ref().unwrap().contains("second:"));
    assert_eq!(
        second.detail.entries[0].answers["fixture.service"],
        GoalAnswer::Unclear
    );
    assert_eq!(
        second.detail.entries[1].answers["fixture.service"],
        GoalAnswer::Failed
    );
    assert_eq!(second.detail.entries[1].activation, "replacement");
    let pending = observe(
        state.path(),
        RUN,
        Some(&row),
        Err("authority unavailable".into()),
        &Coverage::new(),
        start + TimeDelta::minutes(30),
    )
    .unwrap()
    .unwrap();
    assert_eq!(pending.common.state, "pending");
    let recovered = ready(
        &merge,
        "replacement",
        json!({"current":true,"run":"proven","activation_proven":true}),
    );
    let restored = tick(40, &recovered);
    assert_eq!(restored.common.state, "failed");
    assert_eq!(restored.common.reason, second.common.reason);
}

/// Core components need a full day of contiguous observations and regress on loss of coverage.
#[test]
fn close_install_watch_restarts_a_core_watch_after_a_missed_host() {
    let state = tempfile::tempdir().unwrap();
    let merge = "a".repeat(40);
    let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let row = selected(&merge, start);
    chain_record::write(state.path(), &row).unwrap();
    let ready = ready(&merge, "boot", json!({}));
    let unavailable = BTreeMap::new();
    let goals = BTreeMap::from([("first".into(), BTreeSet::from(["bin:pg-spawnd".into()]))]);
    let tick = |minute, coverage: &Coverage| {
        sample_at(
            state.path(),
            &row,
            &goals,
            coverage,
            start + TimeDelta::minutes(minute),
        )
    };
    tick(0, &ready);
    tick(10, &unavailable);
    for minute in (20..1460).step_by(10) {
        assert_eq!(tick(minute, &ready).common.state, "pending");
    }
    assert_eq!(tick(1460, &ready).common.state, "installed");
    assert_eq!(tick(1470, &unavailable).common.state, "pending");
}

/// The locked save rejects a superseded selection and records verified empty scopes explicitly.
#[test]
fn close_install_watch_fences_a_superseded_landing() {
    let state = tempfile::tempdir().unwrap();
    let merge = "a".repeat(40);
    let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let row = selected(&merge, start);
    chain_record::write(state.path(), &row).unwrap();
    let empty = Goals::new();
    let releases = Coverage::new();
    let saved = sample_at(state.path(), &row, &empty, &releases, start);
    assert_eq!(saved.common.state, "no_install");
    let mut moved = selected(&"b".repeat(40), start);
    moved.common.attempt = 2;
    chain_record::write(state.path(), &moved).unwrap();
    let error = observe(
        state.path(),
        RUN,
        Some(&row),
        Ok(empty.clone()),
        &releases,
        start,
    )
    .unwrap_err();
    assert_eq!(error, "selected landing receipt changed");
    assert_eq!(
        chain_record::read::<Install>(state.path(), RUN).unwrap(),
        Some(saved.clone())
    );
    let replacement = sample_at(state.path(), &moved, &empty, &releases, start);
    assert_eq!(replacement.common.state, "no_install");
    assert_eq!(replacement.common.attempt, saved.common.attempt + 1);
    assert_ne!(replacement.detail, saved.detail);
}

/// A coverage advance preserves time, but a replacement process cannot bridge the interval.
#[test]
fn close_install_watch_separates_ancestry_from_process_continuity() {
    let state = tempfile::tempdir().unwrap();
    let merge = "a".repeat(40);
    let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let row = selected(&merge, start);
    chain_record::write(state.path(), &row).unwrap();
    let goals = BTreeMap::from([("first".into(), BTreeSet::from(["fixture.service".into()]))]);
    let make = |process| {
        ready(
            &merge,
            "boot",
            json!({
                "current":true,"run":"proven","activation_proven":true,"process":process,
            }),
        )
    };
    sample_at(state.path(), &row, &goals, &make("one"), start);
    let mut docs = make("one");
    docs.get_mut("first").unwrap().as_mut().unwrap().0 = "b".repeat(40);
    let next = sample_at(
        state.path(),
        &row,
        &goals,
        &docs,
        start + TimeDelta::minutes(10),
    );
    assert_eq!(next.detail.entries[0].watch_start, start);
    let when = start + TimeDelta::minutes(20);
    let after = sample_at(state.path(), &row, &goals, &make("two"), when);
    assert_eq!(after.detail.entries[0].watch_start, when);
}
