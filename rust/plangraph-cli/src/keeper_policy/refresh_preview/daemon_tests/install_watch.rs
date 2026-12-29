use super::*;
use pg_worker_core::run::chain_record::{self, Install, LandingQueue, Receipt};

/// A scheduled applying pass retracts old watch proof without using an unverified queue receipt.
#[test]
fn scheduled_apply_leaves_unverified_install_watch_pending() {
    let Some(py) = super::super::test_support::interpreter_with(
        module_path!(),
        "scheduled_apply_leaves_unverified_install_watch_pending",
        |child| {
            let home = tempfile::tempdir().unwrap();
            child
                .env("HOME", home.path())
                .env_remove("PG_LANDING_HOSTS")
                .env("PG_WATCH_FIXTURE_REGISTRY", home.path().join("hosts.json"));
            home
        },
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, false);
    let registry = PathBuf::from(std::env::var_os("PG_WATCH_FIXTURE_REGISTRY").unwrap());
    py.module("os")
        .unwrap()
        .attr("environ")
        .unwrap()
        .method(
            "__setitem__",
            &[
                &py.text("PG_LANDING_HOSTS").unwrap(),
                &py.text(registry.to_str().unwrap()).unwrap(),
            ],
        )
        .unwrap();
    let root = registry.parent().unwrap();
    let state = root.join("state");
    let run = "run-watch";
    let now = chrono::Utc::now();
    let repo = root.join("release-repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/fixture/plangraph.git",
        ],
    );
    let local_bin = root.join("bin");
    fs::create_dir(&local_bin).unwrap();
    let wire = json!({
        "status":"current", "schema":1, "build_head":fixture.tip, "activated_head":fixture.tip,
        "installed_at_ms":1, "activation_boot":"fixture-boot", "binaries":{"fixture":"a".repeat(64)},
    });
    pg_worker_core::executable_test_support::write_executable(
        local_bin.join("plangraph"),
        format!("#!/bin/sh\nprintf '%s\\n' '{wire}'\n"),
    );
    fs::write(&registry, json!({"version":1,"self":"watch-host","hosts":[{
        "id":"watch-host","aliases":[],"transport":"local","os":"linux","orchestration_only":true,
        "env":{"PG_HOST_ROLES":"keeper","PATH":local_bin}, "state_dir":state,
        "caps":{"max_runs":4,"max_writers":1,"max_seats":1,"max_sessions":4,"mem_floor_mb":1},
        "warmup":{"warmup_s":1,"ramp_mb":{}}, "session_mb":1,"roles":["orchestrate"],
        "repos":{"plangraph":{"root":repo,"worktrees_root":root.join("lanes"),"remote":"origin",
            "import_roots":[],"cache_env":{}}}
    }]}).to_string()).unwrap();
    let queued: Receipt<LandingQueue> = serde_json::from_value(json!({
        "schema":1,"batch_id":"fixture","writer_run_id":run,"repository":"fixture/plangraph",
        "items":[{"key":"plangraph:WATCH","revision":"rev1"}],"time":now,"attempt":1,"state":"merged",
        "number":1,"reviewed_head":fixture.seed,"merge_run_id":"run-merge","merge_commit":fixture.tip,
        "merge_time":now,"since":now,
    })).unwrap();
    let dir = state.join("runs").join(run);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("record.json"), br#"{"origin_receipt":true}"#).unwrap();
    chain_record::write_deferred(&state, &queued).unwrap();
    let mut old = queued.common.clone();
    old.state = "installed".into();
    chain_record::write_deferred(
        &state,
        &Receipt {
            common: old,
            detail: Install {
                entries: Vec::new(),
            },
        },
    )
    .unwrap();

    let scan = py
        .module("types")
        .unwrap()
        .method("SimpleNamespace", &[])
        .unwrap();
    scan.set(
        "_warmed",
        &py.json(&json!({"plangraph":{"target":fixture.tip,
            "merged_history":{&fixture.tip:[[&fixture.seed],{}],&fixture.seed:[[],{}]}}}))
            .unwrap(),
    )
    .unwrap();
    let snapshot = crate::keeper_policy::refresh_preview::release::snapshot(&py, &scan).unwrap();
    let releases = snapshot.tuple_at(1).unwrap();
    let decoded: Value = releases.decode_json().unwrap();
    assert!(decoded["watch-host"][4].as_str().is_some());
    fixture
        .warm
        .method(
            "__setitem__",
            &[&py.text("_release_coverage").unwrap(), &releases],
        )
        .unwrap();

    let report = fixture.pass_request(&json!({"apply":true,"scheduled":true}));
    assert_eq!(report["scan"], "ready", "{report}");
    assert_eq!(
        report["closed"],
        json!(["demo:NEW", "demo:WAIT"]),
        "{report}"
    );
    let pending = chain_record::read::<Install>(&state, run).unwrap().unwrap();
    assert_eq!(pending.common.state, "pending");
    assert_eq!(pending.common.attempt, 2);
    assert!(pending
        .common
        .reason
        .unwrap()
        .contains("authoritative merged writer/head/PR/run"));
}
