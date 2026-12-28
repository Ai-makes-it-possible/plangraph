//! Drive the production dispatcher across the installed outbox and family executor boundaries.
use super::*;
use pg_worker_core::{
    executable_test_support::write_private_executable,
    run::{
        record::RunRecord,
        record_io::{atomic_write_private, ensure_private_dir},
    },
};
use std::{
    fs,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

const FIXTURE: &str = "PG_SPLIT_DISPATCH_FIXTURE";

/// A claimant's refused context starts no seat. A separate dispatcher delivers the result.
#[test]
fn split_dispatch_requires_separate_login_before_starting_seats() {
    if let Some(root) = std::env::var_os(FIXTURE) {
        exercise_dispatch(Path::new(&root));
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let bin = path.join("bin");
    let config = path.join("config");
    fs::create_dir(&bin).unwrap();
    fs::create_dir_all(config.join("plangraph")).unwrap();
    ensure_private_dir(&path.join("proof")).unwrap();
    fs::write(
        config.join("plangraph/hosts.json"),
        json!({"version":1,"self":"fixture","hosts":[{
            "id":"fixture","aliases":[],"transport":"local","os":"linux","state_dir":path.join("state"),
            "session_mb":1,"roles":["review"],
            "caps":{"max_runs":2,"max_writers":1,"max_seats":2,"max_sessions":1,"mem_floor_mb":4096},
            "warmup":{"warmup_s":1,"ramp_mb":{"review":1024}},
            "repos":{"demo":{"root":path.join("repo"),"worktrees_root":path.join("worktrees"),
                "remote":"origin","import_roots":[],"cache_env":{}}}
        }]}).to_string(),
    ).unwrap();
    write_private_executable(
        bin.join("plangraph"),
        r#"#!/bin/sh
set -eu
test "$1" = keeper-outbox
case "$2" in
  part-credit-context)
    test "$4" = demo:ONE
    touch "$PG_SPLIT_DISPATCH_FIXTURE/context-requested"
    if test "$PG_FIXTURE_LOGIN" = claimant; then
      echo 'keeper outbox: keeper HTTP 403: use a separate dispatcher login to deliver split reviews of this item' >&2
      exit 4
    fi
    cat "$PG_SPLIT_DISPATCH_FIXTURE/context.json"
    ;;
  part-credit)
    test "$PG_FIXTURE_LOGIN" = dispatcher
    cp "$4/requests.json" "$PG_SPLIT_DISPATCH_FIXTURE/delivered.json"
    echo '[{"result":"ok"}]'
    ;;
  *) exit 9 ;;
esac
"#,
    );
    let paths = std::env::join_paths(
        [bin]
            .into_iter()
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let name = module_path!().split_once("::").unwrap().1;
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{name}::split_dispatch_requires_separate_login_before_starting_seats"),
            "--nocapture",
        ])
        .env(FIXTURE, path)
        .env("PATH", paths)
        .env("XDG_CONFIG_HOME", config)
        .env("PG_PART_REVIEW_PROOF_ROOT", path.join("proof"))
        .env("PG_URL", "http://127.0.0.1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(path.join("delivered.json").is_file());
}

/// Pin a real Git range and let the dispatcher publish checked fixture seats.
fn exercise_dispatch(root: &Path) {
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "-qm", "base", "--allow-empty"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(repo.join("sample.rs"), "// fixture line\n".repeat(401)).unwrap();
    git(&["add", "sample.rs"]);
    git(&["commit", "-qm", "fixture change\n\nPlan-Item: demo:ONE"]);
    let head = git(&["rev-parse", "HEAD"]);
    let context = json!({"key":"demo:ONE","epoch":7,"round":1,"head":head});
    fs::write(root.join("context.json"), context.to_string()).unwrap();
    let args = json!({"prompt":"Review this item","wait_seconds":10,"no_fallthrough":true,
        "card":{"review_parts":true,"item_key":"demo:ONE","review_checkout":repo,
            "diff_ref":{"repo":repo,"base":base,"head":head}}});
    let legs = ["opencode-go-muse-ember", "opencode-go-subq-savant"].map(|id| {
        let family = pg_worker_core::review_split::required_review_leg(id)
            .unwrap()
            .family;
        json!({"id":id,"family":family,"tool_mode":"tools"})
    });
    let route = json!({"first_leg":legs[0],"legs":legs});
    let state = root.join("state");
    use pg_worker_core::run::{
        group::Confinement,
        supervise::Config,
        supervisor::{Supervisor, SupervisorCfg},
    };
    let supervisor = Supervisor::new(SupervisorCfg::new(Config {
        state_dir: state.clone(),
        confinement: Confinement::Plain,
        ..Config::default()
    }))
    .unwrap();
    let runs = Runs::new(std::sync::Arc::new(supervisor));
    let started = AtomicUsize::new(0);
    let dispatch = || {
        dispatch_with(
            &state,
            args.as_object().unwrap(),
            "fixture",
            &runs,
            &route,
            |_, _, _, route, scopes| {
                fixture_family(&state, &route["first_leg"], &scopes.plan.manifest, &started)
            },
        )
    };

    // Only this isolated child changes the fixture credential, between complete dispatches.
    std::env::set_var("PG_FIXTURE_LOGIN", "claimant");
    let refused = dispatch();
    assert!(
        root.join("context-requested").is_file(),
        "dispatch did not reach Keeper context: {:?}",
        refused
            .as_ref()
            .map(|result| &result["part_credit_gap"])
            .map_err(|error| error.clone().into_error_data())
    );
    assert_eq!(started.load(Ordering::Relaxed), 0, "claimant started seats");
    let error = refused
        .expect_err("claimant context was accepted")
        .into_error_data();
    assert!(
        error.message.contains("separate dispatcher login"),
        "{error:?}"
    );
    assert!(!root.join("delivered.json").exists());

    std::env::set_var("PG_FIXTURE_LOGIN", "dispatcher");
    let outcome = dispatch().unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let parts = outcome["manifest"]["parts"].as_array().unwrap();
    assert_eq!(
        started.load(Ordering::Relaxed),
        REQUIRED_SEATS * parts.len()
    );
    assert_eq!(outcome["verdict"], "REQUEST_CHANGES", "{outcome}");
    assert!(outcome["part_credit_history"].is_object(), "{outcome}");
    assert!(outcome.get("part_credit_gap").is_none(), "{outcome}");
    let requests: Value =
        serde_json::from_slice(&fs::read(root.join("delivered.json")).unwrap()).unwrap();
    assert_eq!(requests.as_array().unwrap().len(), 1);
    for field in ["key", "epoch", "round", "head"] {
        assert_eq!(requests[0][field], context[field]);
    }
}

/// Supply the terminal receipts that a completed family executor would return.
fn fixture_family(
    state: &Path,
    leg: &Value,
    manifest: &ReviewManifest,
    started: &AtomicUsize,
) -> Result<Value, ToolError> {
    let family = leg["family"].as_str().unwrap();
    let group = format!("seats-{family}");
    let digest = manifest.digest();
    let seats: Vec<Value> = manifest.parts.iter().enumerate().map(|(index, part)| {
        started.fetch_add(1, Ordering::Relaxed);
        let id = format!("run-{family}{}", index + 1);
        let scope = crate::review_part_scope::PartDispatch {
            group: &group, manifest, digest: &digest, index, bytes: b"", inline: false,
        }.record();
        let terminal = json!({
            "run_id":id,"host":"fixture","generation":1,"role":"review","status":"completed",
            "exit_code":0,"item_key":"demo:ONE","head_sha":manifest.head,"chosen_leg":leg,
            "served_family":family,"served_model":"fixture-model",
            "witness_kind":"response-side-gateway-call-log",
            "checked_review_repository":"demo","checked_review_paths":part.paths,"review_group":scope,
            "attempts":[{"status":"completed","witness_kind":"response-side-gateway-call-log",
                "served_family":family,"served_model":"fixture-model","finish_reason":"stop"}],
        });
        let answer = if family == "muse" && index == 0 {
            "FINDING: HIGH sample.rs:1 - Fixture dissent\nVERDICT: REQUEST_CHANGES"
        } else {
            "VERDICT: PASS"
        };
        let answer = format!("HEAD: {}\nFILES READ: sample.rs\nTEST-GAMING: no\n{answer}\n", manifest.head);
        let dir = state.join("runs").join(&id);
        ensure_private_dir(&dir).unwrap();
        let record_path = dir.join("record.json");
        atomic_write_private(&record_path, terminal.to_string().as_bytes()).unwrap();
        let mut record = RunRecord::read(state, &id).unwrap();
        crate::checked_run_result::publish(state, &mut record, &terminal, Some(&answer), &Default::default());
        record.save().unwrap();
        pg_spawnd::record_file::read_json(&record_path).unwrap()
    }).collect();
    Ok(json!({"seat_group":group,"manifest_digest":digest,"manifest":manifest,"seats":seats}))
}
