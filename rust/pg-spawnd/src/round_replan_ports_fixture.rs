use super::*;
use std::cell::RefCell;

/// Name returned by the fake GitHub diff. The runner is classified by path without opening it.
pub(super) const SHARED_RUNNER: &str = concat!("tools/", "affected_tests", ".py");

/// Exercise the real adapter exit handling with and without a detached run receipt.
#[cfg(unix)]
#[test]
fn benchmark_refusal_from_system_exec_keeps_submission_retryable() {
    const CHILD: &str = "PG_REPLAN_BENCH_TEST_CHILD";
    if let Some(state) = std::env::var_os(CHILD) {
        let state = PathBuf::from(state);
        let exec = SystemExec(&state);
        for code in ["2", "3"] {
            assert!(matches!(
                exec.run(Tool::Spawner, &strings(&["spawn", code])),
                Err(ToolError::Refused { message, .. }) if message.contains("fixture admission")
            ));
        }
        assert!(matches!(
            exec.run(Tool::Spawner, &strings(&["spawn", "1"])),
            Err(ToolError::Internal(message)) if message.contains("receipt_lost")
        ));
        let receipt = exec
            .run(Tool::Spawner, &strings(&["spawn", "receipt"]))
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let run = parse(&receipt, "planner")
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(run["run_id"], "run-planner");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let adapter = dir.path().join("adapter");
    pg_worker_core::executable_test_support::write_private_executable(
        &adapter,
        "#!/bin/sh\nif [ \"$4\" = receipt ]; then\n  printf '%s\\n' '{\"status\":\"running\",\"run_id\":\"run-planner\"}'\n  exit 3\nfi\nprintf '%s\\n' 'fixture admission' >&2\nexit \"$4\"\n",
    );
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env(CHILD, dir.path())
        .env("PG_SPAWND_ADAPTER", &adapter)
        .env("PLANGRAPH_SUPERVISOR_SCOPE", "0")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// A refused submission retries past the paid-attempt limit and tells routing once.
#[test]
fn failed_planner_submissions_retry_without_charging_and_report_once() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder::default();
    *exec.planner_unavailable.borrow_mut() = true;
    for _ in 0..5 {
        let result = pass(dir.path(), &exec);
        assert!(
            result[0].1.contains("fixture planner launch unavailable"),
            "{result:?}"
        );
    }
    assert_eq!(exec.count("Spawner spawn --role orchestrate"), 5);
    assert_eq!(exec.count("Bus send"), 1);
    *exec.planner_unavailable.borrow_mut() = false;
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
    assert_eq!(exec.count("Bus send"), 2);
}

/// An ambiguous spawn receipt never authorizes a second detached submission.
#[test]
fn a_lost_spawn_receipt_blocks_and_reports_once() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder {
        lost_spawn_receipt: true,
        ..Recorder::default()
    };
    assert!(pass(dir.path(), &exec)[0]
        .1
        .contains("replan_planner_unconfirmed"));
    assert_eq!(pass(dir.path(), &exec)[0].1, "exhausted");
    assert_eq!(exec.count("Spawner spawn"), 1);
    assert_eq!(exec.count("Bus send"), 1);
}

/// An expired unreadable planner keeps its identity and stops polling after three failed reads.
#[test]
fn an_unreadable_expired_planner_blocks_and_reports_once() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder {
        planner_wait_status: Some("running"),
        planner_wait_unavailable: true,
        planner_result_unavailable: true,
        ..Recorder::default()
    };
    let outcome = pass(dir.path(), &exec);
    let path = dir.path().join("replans").join(&outcome[0].0);
    let read = || serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap();
    let mut saved = read();
    saved["plan_run"]["deadline"] = json!(1.0);
    std::fs::write(&path, saved.to_string()).unwrap();
    for _ in 0..2 {
        assert!(pass(dir.path(), &exec)[0].1.contains("unknown run id"));
    }
    assert!(pass(dir.path(), &exec)[0]
        .1
        .contains("replan_planner_unconfirmed"));
    assert_eq!(pass(dir.path(), &exec)[0].1, "exhausted");
    assert_eq!(read()["plan_run"]["id"], "run-planner");
    assert_eq!(read()["plan_attempts"], 1);
    assert_eq!(exec.count("Spawner spawn"), 1);
    assert_eq!(exec.count("Spawner result"), 3);
    assert_eq!(exec.count("Bus send"), 1);
}

/// Metadata failures on passes after the wait deadline spend no planner confirmation polls.
#[test]
fn expired_planner_survives_pr_and_keeper_lookup_failures() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder {
        planner_wait_status: Some("running"),
        planner_wait_unavailable: true,
        ..Recorder::default()
    };
    let outcome = pass(dir.path(), &exec);
    let path = dir.path().join("replans").join(&outcome[0].0);
    let read = || serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap();
    let mut saved = read();
    saved["plan_run"]["deadline"] = json!(1.0);
    std::fs::write(&path, saved.to_string()).unwrap();
    for lookup in [
        "pr files",
        "item description",
        "pr files",
        "item description",
    ] {
        *exec.metadata_failure.borrow_mut() = Some(lookup);
        let outcome = pass(dir.path(), &exec);
        assert!(outcome[0].1.contains(lookup), "{outcome:?}");
    }
    assert!(read()["plan_run"]["expired_polls"].is_null());
    assert_eq!(exec.count("Spawner result"), 0);
    *exec.metadata_failure.borrow_mut() = None;
    let outcome = pass(dir.path(), &exec);
    assert!(
        outcome[0].1.contains("selected leg did not complete"),
        "{outcome:?}"
    );
    assert!(read()["plan_run"].is_null());
    assert_eq!(read()["plan_attempts"], 1);
    assert_eq!(exec.count("Spawner spawn"), 1);
    assert_eq!(exec.count("Spawner result"), 1);
    assert_eq!(exec.count("Spawner cancel"), 1);
    assert_eq!(exec.count("Bus send"), 0);
}

/// A queued prelaunch notice is obsolete once the final plan exists.
#[test]
fn a_saved_plan_suppresses_an_undelivered_prelaunch_notice() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder::default();
    *exec.bus_queues.borrow_mut() = true;
    *exec.planner_unavailable.borrow_mut() = true;
    assert!(pass(dir.path(), &exec)[0].1.contains("launch unavailable"));
    *exec.planner_unavailable.borrow_mut() = false;
    assert_ne!(pass(dir.path(), &exec)[0].1, "done");
    let calls = exec.count("Bus send");
    *exec.bus_queues.borrow_mut() = false;
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
    assert_eq!(exec.count("Bus send"), calls + 1);
    assert!(exec.calls.borrow().last().unwrap().contains("REPLAN"));
}

/// A restart reattaches to the submitted run, including after the wait deadline.
#[test]
fn planner_wait_transport_failure_reattaches_to_the_saved_run() {
    for expired in [false, true] {
        assert_planner_reattaches(expired);
    }
}

fn assert_planner_reattaches(expired: bool) {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let queued = Recorder {
        planner_wait_status: Some("queued"),
        planner_wait_unavailable: true,
        ..Recorder::default()
    };
    let outcome = pass(dir.path(), &queued);
    assert!(outcome[0]
        .1
        .contains("fixture planner wait transport unavailable"));
    let path = dir.path().join("replans").join(&outcome[0].0);
    let read = || serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap();
    assert!(read()["plan_attempts"].is_null());
    assert_eq!(read()["plan_run"]["id"], "run-planner");
    if expired {
        let mut saved = read();
        saved["plan_run"]["deadline"] = json!(1.0);
        std::fs::write(&path, saved.to_string()).unwrap();
    }

    let restarted = Recorder {
        planner_wait_status: Some("running"),
        planner_wait_unavailable: expired,
        ..Recorder::default()
    };
    assert!(pass(dir.path(), &restarted)[0]
        .1
        .contains("selected leg did not complete"));
    assert_eq!(restarted.count("Spawner spawn"), 0);
    assert_eq!(
        restarted.count("Spawner wait run-planner"),
        usize::from(!expired)
    );
    assert_eq!(
        restarted.count("Spawner result run-planner"),
        usize::from(expired)
    );
    assert_eq!(restarted.count("Spawner cancel run-planner"), 1);
    assert_eq!(read()["plan_attempts"], 1);
    assert!(read()["plan_run"].is_null());
}

/// Answers every command like the real tools and records `<tool> <args>`.
#[derive(Default)]
pub(crate) struct Recorder {
    pub(crate) calls: RefCell<Vec<String>>,
    pub(crate) defined: RefCell<Vec<Value>>,
    pub(crate) known: RefCell<Vec<String>>,
    pub(crate) close_fails: RefCell<bool>,
    pub(crate) metadata_failure: RefCell<Option<&'static str>>,
    pub(crate) bus_queues: RefCell<bool>,
    pub(crate) bus_incomplete: RefCell<bool>,
    pub(crate) split_by_area: bool,
    pub(crate) expect_check_failures: bool,
    pub(crate) incomplete_plan: RefCell<bool>,
    pub(crate) group_runner_with_source: bool,
    pub(crate) planner_wait_status: Option<&'static str>,
    pub(crate) planner_unavailable: RefCell<bool>,
    pub(crate) planner_wait_unavailable: bool,
    pub(crate) planner_result_unavailable: bool,
    pub(crate) lost_spawn_receipt: bool,
}
impl Recorder {
    pub(crate) fn count(&self, prefix: &str) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|c| c.starts_with(prefix))
            .count()
    }
}
impl Exec for Recorder {
    fn run(&self, tool: Tool, args: &[String]) -> Result<String, ToolError> {
        self.calls
            .borrow_mut()
            .push(format!("{tool:?} {}", args.join(" ")));
        let word = |n: usize| args.get(n).map(String::as_str).unwrap_or("");
        match (tool, word(0), word(1)) {
            // The route lists the weaker leg first: the scores decide the planner.
            (Tool::Spawner, "route", _) => Ok(json!({"legs":[
                {"id":"first-listed", "roles":["implement","orchestrate"]},
                {"id":"strongest", "roles":["orchestrate"]},
                {"id":"a-just-below", "roles":["orchestrate"]},
                {"id":"unscored", "roles":["orchestrate"]},
                {"id":"review-only", "roles":["review"]}],
                "leg_scores":{"first-listed":10.0, "strongest":46.8, "a-just-below":46.0,
                    "unscored":null, "review-only":99.0}})
            .to_string()),
            (Tool::Spawner, "spawn", _) if *self.planner_unavailable.borrow() => {
                Err(parameter("fixture planner launch unavailable"))
            }
            (Tool::Spawner, "spawn", _) if self.lost_spawn_receipt => Err(ToolError::Internal(
                "fixture adapter lost the launch receipt".into(),
            )),
            (Tool::Spawner, "spawn", _) => {
                let option = |name| &args[args.iter().position(|arg| arg == name).unwrap() + 1];
                assert_eq!(option("--role"), "orchestrate");
                assert_eq!(option("--leg"), "strongest");
                assert!(args.iter().any(|arg| arg == "--leg-only"));
                let prompt = std::fs::read_to_string(option("--prompt-file")).unwrap();
                assert!(prompt.contains("Why: w") && prompt.contains("a/one.rs"));
                assert!(!prompt.contains("Cargo.lock"));
                if self.expect_check_failures {
                    assert!(prompt.contains("\"cause\":\"fast_check\""));
                    assert!(prompt.contains("\"failing_checks\":5"));
                }
                if self.split_by_area {
                    assert!(prompt.contains("HIGH t") && prompt.contains("b/two.rs"));
                    assert!(prompt.contains(SHARED_RUNNER));
                }
                if let Some(status) = self.planner_wait_status {
                    return Ok(json!({"status":status,"run_id":"run-planner",
                        "pid": (status == "running").then_some(123)})
                    .to_string());
                }
                let slices = if *self.incomplete_plan.borrow() {
                    json!([["a/one.rs"], [SHARED_RUNNER]])
                } else if self.group_runner_with_source {
                    json!([["a/one.rs", SHARED_RUNNER], ["b/two.rs"]])
                } else if self.split_by_area {
                    json!([["a/one.rs"], ["b/two.rs"], [SHARED_RUNNER]])
                } else {
                    json!([["a/one.rs"], ["a/two.rs"]])
                };
                let shared = if self.split_by_area && !self.group_runner_with_source {
                    vec![SHARED_RUNNER]
                } else {
                    vec![]
                };
                Ok(
                    json!({"status":"completed","ended":1,"run_id":"run-planner",
                        "chosen_leg":{"id":"strongest"},"stdout_tail":format!("REPLAN: {}", json!({
                        "slices": slices, "shared_test_execution":shared
                    }))})
                    .to_string(),
                )
            }
            (Tool::Spawner, "wait", "run-planner") if self.planner_wait_unavailable => {
                Err(parameter("fixture planner wait transport unavailable"))
            }
            (Tool::Spawner, "result", "run-planner") if self.planner_result_unavailable => {
                Err(parameter("unknown run id"))
            }
            (Tool::Spawner, "wait" | "result", "run-planner") => {
                let status = self.planner_wait_status.expect("initial live planner");
                Ok(json!({"status":status,"run_id":"run-planner",
                    "pid": (status == "running").then_some(123)})
                .to_string())
            }
            (Tool::Spawner, "cancel", "run-planner") => {
                Ok(json!({"status":"cancelled","run_id":"run-planner","exit_code":1}).to_string())
            }
            (Tool::Gh, "pr", "view") if *self.metadata_failure.borrow() == Some("pr files") => {
                Err(parameter("fixture pr files unavailable"))
            }
            (Tool::Gh, "pr", "view") if self.split_by_area => Ok(json!({"files":[
                {"path":"a/one.rs", "additions":700, "deletions":200},
                {"path":"b/two.rs", "additions":80, "deletions":0},
                {"path":SHARED_RUNNER, "additions":30, "deletions":0},
                {"path":"Cargo.lock", "additions":9000, "deletions":0}]})
            .to_string()),
            (Tool::Gh, "pr", "view") => Ok(json!({"files":[
                {"path":"a/one.rs", "additions":700, "deletions":200},
                {"path":"a/two.rs", "additions":800, "deletions":0},
                {"path":"Cargo.lock", "additions":9000, "deletions":0}]})
            .to_string()),
            (Tool::Gh, "pr", "close") if *self.close_fails.borrow() => {
                Err(parameter("replan_gh_failed: gh down"))
            }
            (Tool::Gh, "pr", "close") => Ok(String::new()),
            (Tool::Keeper, "--json", "show")
                if *self.metadata_failure.borrow() == Some("item description") =>
            {
                Err(parameter("fixture item description unavailable"))
            }
            (Tool::Keeper, "--json", "show") if args[2] == "p:I" => Ok(json!({"key":"p:I",
                "kind":"lane", "track":"T3", "owner":"alice", "description":"Why: w\nHow: h"})
            .to_string()),
            (Tool::Keeper, "--json", "show") if self.known.borrow().contains(&args[2]) => {
                Ok("{}".into())
            }
            (Tool::Keeper, "--json", "show") => Err(parameter("not found")),
            (Tool::Keeper, "define", "--file") => {
                let body: Value =
                    serde_json::from_slice(&std::fs::read(&args[2]).unwrap()).unwrap();
                let item = body["items"][0].clone();
                self.known.borrow_mut().push(format!(
                    "{}:{}",
                    item["project"].as_str().unwrap(),
                    item["id"].as_str().unwrap()
                ));
                self.defined.borrow_mut().push(item);
                Ok(String::new())
            }
            (Tool::Bus, "send", "--msg-id") if *self.bus_queues.borrow() => {
                Ok(format!("queued {} (will retry)", args[2]))
            }
            (Tool::Bus, "send", "--msg-id") if *self.bus_incomplete.borrow() => {
                Ok(format!("sent {} seq=None", args[2]))
            }
            (Tool::Bus, "send", "--msg-id") => Ok(format!("sent {} seq=1", args[2])),
            _ => panic!("unexpected command {tool:?} {args:?}"),
        }
    }
}
