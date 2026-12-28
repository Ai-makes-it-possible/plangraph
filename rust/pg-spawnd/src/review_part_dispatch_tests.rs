//! Drive the production dispatcher across the installed outbox and family executor boundaries.
use super::*;
use crate::review_part_keeper::DISPATCHER_TOKEN_FILE;
use pg_worker_core::{
    executable_test_support::write_private_executable,
    review_split::RUN_BOUND_REVIEW_HOLDER,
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

/// A claimant's refused context starts no seat, while generic 403s leave a credit gap.
#[test]
fn split_dispatch_requires_separate_login_before_starting_seats() {
    dispatch_cases(
        "split_dispatch_requires_separate_login_before_starting_seats",
        &[
            "foreign-project",
            "unknown",
            "holder",
            "mixed",
            "stale",
            "malformed",
        ],
    );
}

/// Both outbox commands use the selected credential; an unusable one stops dispatch.
#[test]
fn split_dispatch_uses_the_configured_dispatcher_file() {
    dispatch_cases(
        "split_dispatch_uses_the_configured_dispatcher_file",
        &[
            "dispatcher",
            "default-dispatcher",
            "missing",
            "nonprivate",
            "changed",
        ],
    );
}

/// Context failures do not give later lookups a fresh review budget.
#[test]
fn split_dispatch_stops_context_checks_at_the_review_deadline() {
    dispatch_cases(
        "split_dispatch_stops_context_checks_at_the_review_deadline",
        &["deadline"],
    );
}

/// Enter one test case in the isolated child or dispatch each case from the parent.
fn dispatch_cases(test: &str, cases: &[&str]) {
    if let Some(root) = std::env::var_os(FIXTURE) {
        crate::review_part_keeper::take_dispatcher_setting();
        exercise_dispatch(Path::new(&root), &std::env::var("PG_FIXTURE_CASE").unwrap());
        return;
    }
    for case in cases {
        run_dispatch_fixture(test, case);
    }
}

/// Run each case with its own environment, proof directory and outbox.
fn run_dispatch_fixture(test: &str, case: &str) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let bin = path.join("bin");
    let config = path.join("config");
    fs::create_dir(&bin).unwrap();
    fs::create_dir_all(config.join("plangraph")).unwrap();
    ensure_private_dir(&path.join("proof")).unwrap();
    atomic_write_private(&path.join("claimant"), b"claimant").unwrap();
    atomic_write_private(&path.join("dispatcher"), b"dispatcher").unwrap();
    if matches!(case, "nonprivate" | "default-dispatcher") {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path.join("dispatcher"), fs::Permissions::from_mode(0o644)).unwrap();
    }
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
test -z "${PG_PART_REVIEW_DISPATCHER_TOKEN_FILE+x}"
case "$2" in
  part-credit-context)
    printf '%s\n' "$4" >> "$PG_SPLIT_DISPATCH_FIXTURE/context-keys"
    if test "$PG_FIXTURE_CASE" = changed; then
      test -n "$PG_PART_REVIEW_DISPATCHER_FILE_ID"
      echo "keeper outbox: invalid part review dispatcher credential" >&2
      exit 4
    fi
    cat "$PG_TOKEN_FILE" > "$PG_SPLIT_DISPATCH_FIXTURE/context-input"
    case "$PG_FIXTURE_CASE:$4" in
      foreign-project:demo:ONE|mixed:demo:ONE) echo "keeper outbox: keeper HTTP 403: dispatcher is outside the requested project" >&2; exit 4;;
      unknown:demo:ONE) echo "keeper outbox: keeper HTTP 403" >&2; exit 4;;
      stale:demo:ONE) cat "$PG_SPLIT_DISPATCH_FIXTURE/context.json"; exit 0;;
      malformed:demo:ONE) echo invalid; exit 0;;
      deadline:demo:ONE) echo invalid; exit 0;;
      deadline:demo:TWO) exec sleep 4;;
    esac
    if test "$(cat "$PG_TOKEN_FILE")" = claimant; then
      echo "keeper outbox: $PG_FIXTURE_HOLDER_REASON" >&2
      exit 4
    fi
    cat "$PG_SPLIT_DISPATCH_FIXTURE/context.json"
    ;;
  part-credit)
    cat "$PG_TOKEN_FILE" > "$PG_SPLIT_DISPATCH_FIXTURE/delivery-input"
    test "$(cat "$PG_TOKEN_FILE")" = dispatcher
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
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", &format!("{name}::{test}"), "--nocapture"])
        .env(FIXTURE, path)
        .env("PATH", paths)
        .env("XDG_CONFIG_HOME", config)
        .env("PG_PART_REVIEW_PROOF_ROOT", path.join("proof"))
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_FIXTURE_CASE", case)
        .env("PG_FIXTURE_HOLDER_REASON", RUN_BOUND_REVIEW_HOLDER)
        .env("PG_TOKEN_FILE", path.join("claimant"))
        .env_remove(DISPATCHER_TOKEN_FILE);
    match case {
        "dispatcher" | "nonprivate" | "changed" => {
            child.env(DISPATCHER_TOKEN_FILE, path.join("dispatcher"));
        }
        "default-dispatcher" => {
            child.env("PG_TOKEN_FILE", path.join("dispatcher"));
        }
        "missing" => {
            child.env(DISPATCHER_TOKEN_FILE, path.join("missing"));
        }
        _ => {}
    }
    let output = child.output().unwrap();
    assert!(
        output.status.success(),
        "{case}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        path.join("delivered.json").is_file(),
        matches!(case, "dispatcher" | "default-dispatcher")
    );
}

/// Pin a real Git range and let the dispatcher publish checked fixture seats.
fn exercise_dispatch(root: &Path, case: &str) {
    let has_later_holder = matches!(case, "mixed" | "stale" | "malformed");
    let deadline_case = case == "deadline";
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
    let first_head = git(&["rev-parse", "HEAD"]);
    if has_later_holder || deadline_case {
        fs::write(repo.join("second.rs"), "// second item\n").unwrap();
        git(&["add", "second.rs"]);
        git(&["commit", "-qm", "second change\n\nPlan-Item: demo:TWO"]);
    }
    if deadline_case {
        fs::write(repo.join("last.rs"), "// last item\n").unwrap();
        git(&["add", "last.rs"]);
        git(&["commit", "-qm", "last change\n\nPlan-Item: demo:Z"]);
    }
    let head = git(&["rev-parse", "HEAD"]);
    let context_head = if case == "stale" { &first_head } else { &head };
    let context = json!({"key":"demo:ONE","epoch":7,"round":1,"head":context_head});
    fs::write(root.join("context.json"), context.to_string()).unwrap();
    let mut args = json!({"prompt":"Review this item","wait_seconds":10,"no_fallthrough":true,
        "card":{"review_parts":true,"item_key":"demo:ONE","review_checkout":repo,
            "diff_ref":{"repo":repo,"base":base,"head":head}}});
    if has_later_holder {
        args["card"]["item_keys"] = json!(["demo:ONE", "demo:TWO"]);
    }
    if deadline_case {
        args["wait_seconds"] = json!(2);
        args["card"]["item_keys"] = json!(["demo:ONE", "demo:TWO", "demo:Z"]);
    }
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

    let start = std::time::Instant::now();
    let result = dispatch();
    if deadline_case {
        assert!(start.elapsed() < std::time::Duration::from_secs(4));
        assert_eq!(started.load(Ordering::Relaxed), 0);
        let error = result.expect_err("unchecked items must stop dispatch");
        let message = error.into_error_data().message;
        assert!(
            message.contains("not checked: demo:TWO, demo:Z"),
            "{message}"
        );
        assert_eq!(
            fs::read_to_string(root.join("context-keys")).unwrap(),
            "demo:ONE\ndemo:TWO\n"
        );
        return;
    }
    if has_later_holder || matches!(case, "holder" | "missing" | "nonprivate" | "changed") {
        assert_eq!(started.load(Ordering::Relaxed), 0);
        let error = result
            .expect_err("dispatch should have been refused")
            .into_error_data();
        assert!(error.message.contains(DISPATCHER_TOKEN_FILE), "{error:?}");
        if has_later_holder || case == "holder" {
            assert!(
                error.message.contains("separate dispatcher login"),
                "{error:?}"
            );
            assert_eq!(
                fs::read_to_string(root.join("context-input")).unwrap(),
                "claimant"
            );
            let keys = fs::read_to_string(root.join("context-keys")).unwrap();
            let expected = if has_later_holder {
                "demo:ONE\ndemo:TWO\n"
            } else {
                "demo:ONE\n"
            };
            assert_eq!(keys, expected);
        } else {
            assert!(error.message.contains("readable private"), "{error:?}");
            assert!(!root.join("context-input").exists());
        }
        assert!(!root.join("delivery-input").exists());
        return;
    }
    let outcome = result.unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let parts = outcome["manifest"]["parts"].as_array().unwrap();
    assert_eq!(
        started.load(Ordering::Relaxed),
        REQUIRED_SEATS * parts.len()
    );
    assert_eq!(outcome["verdict"], "REQUEST_CHANGES", "{outcome}");
    if !matches!(case, "dispatcher" | "default-dispatcher") {
        assert!(outcome["part_credit_gap"].is_string(), "{outcome}");
        assert!(!root.join("delivery-input").exists());
        return;
    }
    for call in ["context-input", "delivery-input"] {
        assert_eq!(fs::read_to_string(root.join(call)).unwrap(), "dispatcher");
    }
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
