use super::{binary, marker_script, TempDir};
use serde_json::{json, Value};
use std::process::Command;

/// A launcher must receive the executable the monitor checked, even if the alias changes.
#[cfg(target_os = "linux")]
#[test]
fn worker_launch_uses_the_canonical_executable_it_checked() {
    use pg_worker_core::run::{
        group::{
            Confinement, Grouped, LaunchError, LaunchSpec, Launcher, RunLimits, SystemLauncher,
        },
        record::{new_job_id, new_run_id, RunRecord},
        supervise::{self, Config, NoLimit, RunSpec, Runtime},
    };
    use std::{fs, os::unix::fs::symlink, path::PathBuf, sync::Arc};

    struct Retarget(PathBuf);
    impl Launcher for Retarget {
        fn launch(
            &self,
            unit: &str,
            spec: &LaunchSpec<'_>,
            mode: &Confinement,
            limits: &RunLimits,
        ) -> Result<Grouped, LaunchError> {
            fs::remove_file(&self.0)?;
            symlink("muse", &self.0)?;
            SystemLauncher.launch(unit, spec, mode, limits)
        }
    }

    let state = TempDir::new();
    let root = state.path();
    marker_script(&root.join("opencode"), "permitted", None);
    marker_script(&root.join("muse"), "retired", None);
    let alias = root.join("client");
    symlink("opencode", &alias).unwrap();
    let rt = Runtime::with(
        Config {
            state_dir: root.into(),
            confinement: Confinement::Plain,
            ..Config::default()
        },
        Arc::new(NoLimit),
        Arc::new(Retarget(alias.clone())),
    );
    let run_id = new_run_id();
    let spec = RunSpec {
        run_id: run_id.clone(),
        job_id: new_job_id(),
        program: alias.into(),
        args: vec![],
        cwd: root.into(),
        env: vec![],
        stdin: None,
        base: Default::default(),
        events: vec![],
        finish: None,
        allow_shas: Default::default(),
    };
    supervise::start(&rt, spec).unwrap().join().unwrap();
    let record = RunRecord::read(root, &run_id).unwrap().to_value();
    assert_eq!(record["status"], "completed", "{record}");
    assert!(root.join("permitted").is_file());
    assert!(!root.join("retired").exists());
}

#[test]
fn installed_pins_resolve_retired_ids_and_compatibility_option_prefixes() {
    let state = TempDir::new();
    let route = state.path().join("adapter");
    pg_worker_core::executable_test_support::write_executable(
        &route,
        "#!/bin/sh\nif [ \"$3\" = catalog ]; then\n  printf '%s' '[{\"id\":\"installed-alias\",\"model\":\"meta-api/model\",\"roles\":[]}]'\nelse\n  printf 'child called'\nfi\n",
    );
    for args in [
        vec!["spawn", "--leg", "opencode-meta-muse-ember"],
        vec!["spawn", "--leg=opencode-console-muse-spark"],
        vec!["spawn", "--mode", "meta/model"],
        vec!["spawn", "--mod=console-meta/model"],
        vec!["spawn", "--m=meta_api/model"],
        vec!["spawn", "--leg=installed-alias"],
        vec!["probe", "--le=opencode-meta-muse-ember"],
        vec!["probe", "--leg", "installed-alias"],
    ] {
        let output = Command::new(binary::spawnd())
            .arg("--st")
            .arg(state.path())
            .args(&args)
            .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
            .env("PG_SPAWND_ADAPTER", &route)
            .env("META_API_KEY", "fixture")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("gateway_transport_disabled"),
            "{args:?}: {output:?}"
        );
    }
    let output = Command::new(binary::spawnd())
        .arg("--state")
        .arg(state.path())
        .args([
            "spawn",
            "--mode=opencode-go/model",
            "--",
            "--model=meta/model",
        ])
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .env("PG_SPAWND_ADAPTER", &route)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"child called");
}

/// The installed route uses current transport facts and keeps the remaining candidate order.
#[test]
fn installed_route_reports_transport_and_expiry_skips() {
    let state = TempDir::new();
    let route = state.path().join("adapter");
    let meta =
        json!({"id":"meta-leg","model":"meta/muse-ember","harness":"opencode","roles":["review"]});
    let disabled = json!({"id":"held","model":"omniroute/held","harness":"opencode","roles":["review"],"disabled":"operator hold","expires":4102444800_u64});
    let go = json!({"id":"go","model":"opencode-go/muse-ember","harness":"opencode","roles":["review"],"disabled":"old hold","expires":1});
    let router = json!({"id":"openrouter","model":"openrouter/meta-llama/model","harness":"opencode","roles":["review"]});
    marker_script(
        &route,
        "routed",
        Some(&json!({
            "first_leg":meta,"legs":[meta,disabled,go,router],
            "review_seats":[meta,go],"smart_review_candidates":["meta-leg","go"],
            "seat_coverage":[{"leg":"meta-leg"},{"leg":"go"}],
            "skipped":[{"leg":"other","reason":"limited"}]
        })),
    );
    let output = Command::new(binary::spawnd())
        .args(["route", "--card", "{}", "--role", "review", "--json"])
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .env("PG_SPAWND_ADAPTER", &route)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["first_leg"], go);
    assert_eq!(plan["legs"], json!([go, router]));
    assert_eq!(plan["review_seats"], json!([go]));
    assert_eq!(plan["smart_review_candidates"], json!(["go"]));
    assert_eq!(plan["seat_coverage"], json!([{"leg":"go"}]));
    assert_eq!(plan["skipped"][0]["reason"], "limited");
    assert_eq!(plan["skipped"][1]["code"], "gateway_transport_disabled");
    assert_eq!(plan["skipped"][2]["evidence"]["reason"], "operator hold");
}

/// The separately rendered first row must pass the same policy as the list of legs.
#[test]
fn installed_route_refuses_a_conflicting_first_binding() {
    let state = TempDir::new();
    let route = state.path().join("adapter");
    let bound = json!({"id":"first","model":"opencode-go/muse-ember","harness":"opencode"});
    let retired = json!({"id":"first","model":"console-meta/muse-spark","harness":"opencode"});
    let backup = json!({"id":"backup","model":"openrouter/model","harness":"opencode"});
    marker_script(
        &route,
        "routed",
        Some(&json!({"first_leg":retired,"legs":[bound,backup]})),
    );
    let output = Command::new(binary::spawnd())
        .args(["route", "--card", "{}", "--json"])
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .env("PG_SPAWND_ADAPTER", &route)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["first_leg"], backup);
    assert_eq!(plan["legs"], json!([backup]));
    assert_eq!(plan["skipped"].as_array().unwrap().len(), 1);
    assert_eq!(plan["skipped"][0]["code"], "gateway_transport_disabled");
}
