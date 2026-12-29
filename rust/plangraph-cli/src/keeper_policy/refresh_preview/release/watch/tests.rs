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

/// Exercise a replacement tick with the real receipt store and release ancestry index.
#[test]
fn close_install_watch_resumes_and_distinguishes_failure_from_missing() {
    let state = tempfile::tempdir().unwrap();
    let (merge, descendant, stale) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
    let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let row = selected(&merge, start);
    let history = serde_json::from_value(json!({
        &descendant: [[&merge], null], &merge: [[&stale], null], &stale: [[], null],
    }))
    .unwrap();
    let at = |revision: &str, failed| {
        Some(json!({
            "revision": revision, "binaries": {"fixture": "hash"}, "activation": "fixture-release",
            "unit_health": {"fixture.service": {"current": true, "run": "proven", "failed": failed}},
        }))
    };
    let goals = BTreeMap::from([
        ("first".into(), BTreeSet::from(["fixture.service".into()])),
        ("second".into(), BTreeSet::from(["bin:fixture".into()])),
    ]);
    let tick = |hours, first, second| {
        let releases = coverage(
            &history,
            BTreeMap::from([("first".into(), first), ("second".into(), second)]),
            Instant::now() + Duration::from_secs(1),
        );
        observe(
            state.path(),
            &row,
            &goals,
            &releases,
            start + TimeDelta::hours(hours),
        )
        .unwrap()
    };
    let initial = tick(0, at(&descendant, false), at(&stale, false));
    assert_eq!(initial.common.state, "pending");
    assert!(initial.detail.entries[0].contains_merge_commit);
    assert!(!initial.detail.entries[1].contains_merge_commit);
    assert_eq!(tick(0, at(&descendant, false), None), initial);
    let resumed = tick(2, at(&descendant, false), at(&descendant, false));
    assert_eq!(resumed.common.state, "pending");
    assert_eq!(resumed.detail.entries[0].watch_start, start);
    assert_eq!(
        resumed.detail.entries[0].watch_end,
        start + TimeDelta::hours(2)
    );
    let failed = tick(3, at(&descendant, true), at(&descendant, false));
    assert_eq!(failed.common.state, "failed");
    assert_eq!(
        failed.detail.entries[0].answers["fixture.service"],
        GoalAnswer::Failed
    );
    assert_eq!(
        failed.detail.entries[0].watch_end,
        failed.detail.entries[0].watch_start
    );
    assert_eq!(
        tick(4, at(&descendant, false), at(&descendant, false)),
        failed
    );

    let green = |hours, targets: &Goals| {
        let state = tempfile::tempdir().unwrap();
        let releases = coverage(
            &history,
            BTreeMap::from([
                ("first".into(), at(&descendant, false)),
                ("second".into(), at(&descendant, false)),
            ]),
            Instant::now() + Duration::from_secs(1),
        );
        observe(state.path(), &row, targets, &releases, start).unwrap();
        let saved = observe(
            state.path(),
            &row,
            targets,
            &releases,
            start + TimeDelta::hours(hours),
        )
        .unwrap();
        (state, releases, saved)
    };
    let (green_state, releases, green) = green(2, &goals);
    assert_eq!(green.common.state, "installed");
    assert_eq!(
        observe(
            green_state.path(),
            &row,
            &goals,
            &releases,
            start + TimeDelta::hours(3)
        )
        .unwrap(),
        green
    );
    let changed = selected(&descendant, start);
    let restarted = observe(
        green_state.path(),
        &changed,
        &goals,
        &releases,
        start + TimeDelta::hours(3),
    )
    .unwrap();
    assert_eq!(restarted.common.state, "pending");
    let mut wrong_roster = changed;
    wrong_roster.common.items[0].revision = "rev2".into();
    assert!(observe(
        green_state.path(),
        &wrong_roster,
        &goals,
        &releases,
        start + TimeDelta::hours(5)
    )
    .is_err());
    assert_eq!(
        chain_record::read::<Install>(green_state.path(), RUN).unwrap(),
        Some(restarted)
    );
}

/// Core components need 24 good hours on the current activation after a coverage gap.
#[test]
fn close_install_watch_restarts_a_core_watch_after_a_missed_host() {
    let state = tempfile::tempdir().unwrap();
    let merge = "a".repeat(40);
    let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let row = selected(&merge, start);
    let reports = BTreeMap::from([(
        "core".into(),
        Some(json!({
            "revision": &merge, "binaries": {"pg-spawnd": "hash"}, "activation": "active",
        })),
    )]);
    let history = serde_json::from_value(json!({&merge: [[], null]})).unwrap();
    let ready = coverage(&history, reports, Instant::now() + Duration::from_secs(1));
    let unavailable = BTreeMap::from([("core".into(), None)]);
    let goals = BTreeMap::from([("core".into(), BTreeSet::from(["bin:pg-spawnd".into()]))]);
    let tick = |hours, coverage: &Coverage| {
        observe(
            state.path(),
            &row,
            &goals,
            coverage,
            start + TimeDelta::hours(hours),
        )
        .unwrap()
    };
    assert_eq!(tick(0, &ready).common.state, "pending");
    assert_eq!(tick(2, &ready).common.state, "pending");
    assert_eq!(tick(23, &unavailable).common.state, "pending");
    assert_eq!(
        tick(24, &ready).detail.entries[0].watch_start,
        start + TimeDelta::hours(24)
    );
    assert_eq!(tick(47, &ready).common.state, "pending");
    assert_eq!(tick(48, &ready).common.state, "installed");
    assert_eq!(tick(49, &unavailable).common.state, "pending");
}

/// The controller tick saves only the local merged receipt for its configured repository.
#[test]
fn close_install_watch_tick_uses_the_frozen_merge_and_local_queue() {
    use crate::keeper_policy::refresh_preview::{
        daemon::test_support::interpreter_with, scope::tests::delivery::harness::Harness, Session,
    };
    use pg_worker_core::{git_test_support, run::chain_record::Step};
    use std::fs;

    let Some(py) = interpreter_with(
        module_path!(),
        "close_install_watch_tick_uses_the_frozen_merge_and_local_queue",
        |child| {
            let root = tempfile::tempdir().unwrap();
            child.env("PG_LANDING_HOSTS", root.path().join("hosts.json"));
            root
        },
    ) else {
        return;
    };
    let registry = std::path::PathBuf::from(std::env::var_os("PG_LANDING_HOSTS").unwrap());
    let root = registry.parent().unwrap();
    let state = root.join("state");
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    fs::write(&registry, json!({"version":1,"self":"watch-host","hosts":[{
        "id":"watch-host","aliases":[],"transport":"local","os":"linux","orchestration_only":true,
        "env":{"PG_HOST_ROLES":"keeper"}, "state_dir":state,
        "caps":{"max_runs":4,"max_writers":1,"max_seats":1,"max_sessions":4,"mem_floor_mb":1},
        "warmup":{"warmup_s":1,"ramp_mb":{}}, "session_mb":1,"roles":["orchestrate"],
        "repos":{"plangraph":{"root":repo,"worktrees_root":root.join("lanes"),"remote":"origin",
            "import_roots":[],"cache_env":{}}}
    }]}).to_string()).unwrap();
    let git = |args: &[&str]| {
        let output = git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/fixture/plangraph.git",
    ]);
    fs::create_dir_all(repo.join("deploy/systemd")).unwrap();
    fs::write(
        repo.join("deploy/manifest.toml"),
        concat!(
            "[[unit]]\nname = 'fixture'\nfiles = ['fixture.service']\n",
            "enable = 'fixture.service'\nhosts = ['keeper']\nfirst_run = 'fixture'\n"
        ),
    )
    .unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(
        repo.join("deploy/systemd/fixture.service"),
        "[Unit]\nDescription=Fixture\n",
    )
    .unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "land\n\nPlan-Item: plangraph:WATCH"]);
    let head = git(&["rev-parse", "HEAD"]);
    let selected = selected(&head, Utc::now());
    chain_record::write(&state, &selected).unwrap();
    let mut foreign = selected.clone();
    foreign.common.writer_run_id = "run-foreign".into();
    foreign.common.repository = "fixture/foreign".into();
    chain_record::write(&state, &foreign).unwrap();
    let mut copied = selected;
    copied.common.writer_run_id = "run-copied".into();
    chain_record::import(
        &state,
        "run-copied",
        "other-controller",
        LandingQueue::FILE,
        &json!(copied),
        true,
    )
    .unwrap();

    let harness = Harness::new(&py, &repo, &json!({"plangraph":{"path":repo}}), false);
    let items = py
        .json(&json!({"plangraph:WATCH":{"description":"Deploy-Hosts: watch-host"}}))
        .unwrap();
    harness
        .store
        .set("_item", &items.attr("get").unwrap())
        .unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let reader = py
        .module("contextlib")
        .unwrap()
        .method("nullcontext", &[&harness.store])
        .unwrap();
    harness
        .server
        .set(
            "read_store",
            &mock.call(&[], &[("return_value", &reader)]).unwrap(),
        )
        .unwrap();
    let history = json!({&head: [[&base], {"sha": &head}], &base: [[], {"sha": &base}]});
    let releases = coverage(
        &serde_json::from_value(history.clone()).unwrap(),
        BTreeMap::from([(
            "watch-host".into(),
            Some(json!({"revision":head,"activation":"fixture","binaries":{},
            "unit_health":{"fixture.service":{"current":true,"run":"proven"}}})),
        )]),
        Instant::now() + Duration::from_secs(1),
    );
    let session = Session::with_server(&py, &harness.server).unwrap();
    session
        .refresh
        .set(
            "_bundle",
            &py.json(&json!({
                "_warmed":{"plangraph":{"merged_history":history}}, "_release_coverage":releases,
            }))
            .unwrap(),
        )
        .unwrap();
    tick(&session);
    let installed = chain_record::read::<Install>(&state, RUN).unwrap().unwrap();
    assert_eq!(installed.common.state, "pending");
    assert_eq!(
        installed.detail.entries[0].answers["fixture.service"],
        GoalAnswer::Passed
    );
    for run in ["run-foreign", "run-copied"] {
        assert!(chain_record::read::<Install>(&state, run)
            .unwrap()
            .is_none());
    }
}
