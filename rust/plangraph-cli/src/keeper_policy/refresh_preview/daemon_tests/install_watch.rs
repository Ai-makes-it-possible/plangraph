use super::*;
use pg_worker_core::run::chain_record::{self, Install, LandingQueue, Receipt};

/// Run the native preview with a private config and a disposable committed view.
fn preview(fixture: &Fixture<'_>) -> Value {
    let py = fixture.py;
    pg_worker_core::run::record_io::atomic_write_private(
        &fixture._root.path().join("keeper.json"),
        b"{}",
    )
    .unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let view = py
        .module("plangraph.keeper.store")
        .unwrap()
        .method("Store", &[&none])
        .unwrap();
    let empty = py
        .json(&json!({
            "closed":[],"listed":[],"deployment_pending":[],"parts":[],"would_close":[]
        }))
        .unwrap();
    let page = constant_mock(py, &empty);
    view.set("_close_merged_auto", &page).unwrap();
    let committed = py
        .module("contextlib")
        .unwrap()
        .method("nullcontext", &[&view])
        .unwrap();
    let reader = py
        .module("unittest.mock")
        .unwrap()
        .attr("patch")
        .unwrap()
        .attr("object")
        .unwrap()
        .call(
            &[
                &py.module("plangraph.keeper.api")
                    .unwrap()
                    .attr("KeeperHTTPServer")
                    .unwrap(),
                &py.text("read_store").unwrap(),
                &constant_mock(py, &committed),
            ],
            &[],
        )
        .unwrap();
    let report = py
        .with(&reader, |_| {
            Ok(fixture.pass_request(&json!({"apply":false,"scheduled":true,"full":true})))
        })
        .unwrap();
    assert_eq!(report["scan"], "ready", "{report}");
    assert_eq!(
        page.attr("call_count")
            .unwrap()
            .decode_json::<u64>()
            .unwrap(),
        1
    );
    report
}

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
    let runs = state.join("runs");
    fs::create_dir_all(&runs).unwrap();
    for index in 0..65 {
        fs::create_dir(runs.join(format!("run-history{index}"))).unwrap();
    }
    // Discovery has already passed this entry when the next applying pass retries it.
    let first = fs::read_dir(&runs).unwrap().next().unwrap().unwrap();
    let run = first.file_name().into_string().unwrap();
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
    let dir = first.path();
    fs::write(dir.join("record.json"), br#"{"origin_receipt":true}"#).unwrap();
    chain_record::write_deferred(&state, &queued).unwrap();
    let mut old = queued.common.clone();
    old.state = "installed".into();
    let old = Receipt {
        common: old,
        detail: Install::default(),
    };
    chain_record::write_deferred(&state, &old).unwrap();
    let read = || {
        chain_record::read::<Install>(&state, &run)
            .unwrap()
            .unwrap()
    };
    assert_eq!(preview(&fixture)["closed"], json!([]));
    assert_eq!(read(), old);

    let busy = pg_worker_core::lockfile::try_lock(&dir.join("chain/lock"))
        .unwrap()
        .unwrap();
    let report = fixture.pass_request(&json!({"apply":true,"scheduled":true}));
    assert_eq!(report["scan"], "ready", "{report}");
    assert_eq!(
        report["closed"],
        json!(["demo:NEW", "demo:WAIT"]),
        "{report}"
    );
    assert_eq!(read(), old);
    drop(busy);
    fixture.pass_request(&json!({"apply":true,"scheduled":true}));
    let pending = read();
    assert_eq!(pending.common.state, "pending");
    assert_eq!(pending.common.attempt, 2);
    assert!(pending
        .common
        .reason
        .unwrap()
        .contains("authoritative merged writer/head/PR/run"));
}
