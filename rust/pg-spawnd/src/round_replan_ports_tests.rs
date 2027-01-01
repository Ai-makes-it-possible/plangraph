use super::*;
#[path = "round_replan_ports_fixture.rs"]
pub(crate) mod fixture;
use fixture::Recorder;

#[test]
fn a_refusal_runs_to_completion_through_the_command_ports() {
    let dir = tempfile::tempdir().unwrap();
    let refused = replan::tests::refused_run(dir.path());
    assert_eq!(refused["replan"], "queued");
    let exec = Recorder {
        split_by_area: true,
        ..Recorder::default()
    };
    let done = pass(dir.path(), &exec);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].1, "done");
    // The PR's files and the legs come from gh and the route; the lockfile is not counted.
    assert_eq!(exec.count("Gh pr view https://forge/p/1 --json files"), 1);
    assert_eq!(exec.count("Spawner route --role orchestrate --json"), 1);
    assert_eq!(exec.count("Spawner spawn --role orchestrate"), 1);
    // The planner splits the areas and isolates the runner even though all three fit together.
    let defined = exec.defined.borrow();
    assert_eq!(defined.len(), 3);
    assert_eq!(defined[0]["id"], "I-S1");
    assert_eq!(defined[0]["project"], "p");
    assert_eq!(defined[0]["track"], "T3");
    assert_eq!(defined[0]["owner"], "alice");
    // Every slice hangs under its parent: the keeper rejects an item with no path to a goal.
    assert_eq!(defined[0]["under"], "p:I");
    assert_eq!(defined[1]["under"], "p:I");
    // The planner is the leg with the highest catalog score, not the first one the route lists.
    let job = std::fs::read_dir(dir.path().join("replans"))
        .unwrap()
        .filter_map(|e| e.ok())
        .find(|e| e.path().extension().is_some_and(|x| x == "json"))
        .unwrap();
    let job: Value = serde_json::from_slice(&std::fs::read(job.path()).unwrap()).unwrap();
    assert_eq!(job["plan"]["leg"], "strongest");
    assert_eq!(job["plan"]["slices"][0]["files"], json!(["a/one.rs"]));
    assert_eq!(job["plan"]["slices"][1]["files"], json!(["b/two.rs"]));
    assert_eq!(
        job["plan"]["slices"][2]["files"],
        json!(["tools/affected_tests.py"])
    );
    // Every open finding of the last round rides on every slice, verbatim.
    for item in defined.iter() {
        assert!(item["description"].as_str().unwrap().contains("HIGH t"));
        assert!(item["description"].as_str().unwrap().contains("Why:"));
        assert!(item["description"].as_str().unwrap().contains("How:"));
    }
    assert_eq!(exec.count("Gh pr close https://forge/p/1"), 1);
    let sent: Vec<_> = exec
        .calls
        .borrow()
        .iter()
        .filter(|c| c.starts_with("Bus send --msg-id"))
        .cloned()
        .collect();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("routing REPLAN p:I no_progress | PR https://forge/p/1 closed unmerged | slices p:I-S1 p:I-S2 p:I-S3"));
    // The next pass changes nothing.
    let before = exec.calls.borrow().len();
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
    assert_eq!(exec.calls.borrow().len(), before);
}

#[test]
fn a_failed_close_leaves_the_slices_defined_once_and_the_retry_finishes() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder::default();
    *exec.close_fails.borrow_mut() = true;
    assert!(pass(dir.path(), &exec)[0].1.contains("gh down"));
    assert_eq!(exec.count("Bus send"), 0);
    *exec.close_fails.borrow_mut() = false;
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
    assert_eq!(exec.defined.borrow().len(), 2);
    assert_eq!(exec.count("Bus send"), 1);
}

#[test]
fn a_slice_the_keeper_already_knows_is_not_defined_again() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder::default();
    exec.known.borrow_mut().push("p:I-S1".into());
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
    let defined = exec.defined.borrow();
    assert_eq!(defined.len(), 1);
    assert_eq!(defined[0]["id"], "I-S2");
}

/// A partial planner response cannot define slices, close the PR or send a report.
#[test]
fn an_incomplete_planner_response_leaves_the_job_pending() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder {
        split_by_area: true,
        ..Recorder::default()
    };
    *exec.incomplete_plan.borrow_mut() = true;
    assert!(pass(dir.path(), &exec)[0]
        .1
        .contains("every counted file once"));
    assert!(exec.defined.borrow().is_empty());
    assert_eq!(exec.count("Gh pr close"), 0);
    assert_eq!(exec.count("Bus send"), 0);
    *exec.incomplete_plan.borrow_mut() = false;
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
}

/// The job enforces isolation for known shared runners even when the planner omits the label.
#[test]
fn a_planner_cannot_group_the_shared_runner_with_another_file() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder {
        split_by_area: true,
        group_runner_with_source: true,
        ..Recorder::default()
    };
    assert!(pass(dir.path(), &exec)[0].1.contains("isolated slice"));
    assert!(exec.defined.borrow().is_empty());
    assert_eq!(exec.count("Gh pr close"), 0);
}

#[test]
fn the_spawn_server_starts_the_replan_runner() {
    // Check both transport entry points without needing an unrestricted socket or named pipe.
    let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/serve.rs"))
        .unwrap()
        .replace("\r\n", "\n");
    let background = source.split_once("fn start_background(").unwrap().1;
    assert!(background
        .split("\n}\n")
        .next()
        .unwrap()
        .contains("round_replan_ports::start(state.into(), rss)"));
    for transport in ["unix", "windows"] {
        let entry = source
            .split_once(&format!("#[cfg({transport})]\npub(crate) fn run("))
            .unwrap()
            .1;
        let entry = entry.split("\n}\n").next().unwrap();
        let recover = entry.find("= prepare_supervisor(").unwrap();
        let start = entry.find("start_background(").unwrap();
        let serve = entry.find(&format!("serve_{transport}(")).unwrap();
        assert!(recover < start && start < serve, "{transport}");
        let listener = source
            .split_once(&format!("async fn serve_{transport}("))
            .unwrap()
            .1;
        assert!(listener
            .split("\n}\n")
            .next()
            .unwrap()
            .contains("spawn_session("));
    }
}

/// The bus answering with one fixed reply.
struct Reply(String);
impl Exec for Reply {
    fn run(&self, _: Tool, _: &[String]) -> Result<String, ToolError> {
        Ok(self.0.clone())
    }
}

#[test]
fn only_a_receipt_with_the_sent_id_and_a_numeric_sequence_is_an_acknowledgment() {
    let key = "ab".repeat(16);
    let sent = |out: &str| {
        let bus = Reply(out.to_owned());
        let ports = CommandPorts {
            exec: &bus,
            state: Path::new("unused"),
        };
        ports.send_routing(&key, "line").is_ok()
    };
    assert!(sent(&format!("sent {key} seq=7\n")));
    for bad in [
        format!("sent {key} seq=None"),
        format!("sent {key} seq="),
        format!("sent {key}"),
        format!("sent {} seq=7", "cd".repeat(16)),
        format!("queued {key} (will retry)"),
        format!("sent {key} seq=7 extra"),
        String::new(),
    ] {
        assert!(!sent(&bad), "{bad}");
    }
}

#[test]
fn an_incomplete_receipt_leaves_the_job_in_sending() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder::default();
    *exec.bus_incomplete.borrow_mut() = true;
    assert!(pass(dir.path(), &exec)[0]
        .1
        .contains("replan_bus_unacknowledged"));
    *exec.bus_incomplete.borrow_mut() = false;
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
}

#[test]
fn a_leg_scoring_a_fraction_higher_wins_and_the_name_does_not_decide() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder::default();
    let legs = CommandPorts {
        exec: &exec,
        state: dir.path(),
    }
    .legs()
    .ok()
    .unwrap();
    let score = |name: &str| legs.iter().find(|l| l.name == name).unwrap().intelligence;
    assert!(score("strongest") > score("a-just-below"));
    assert_eq!(replan::strongest_leg(&legs).unwrap().name, "strongest");
}

#[test]
fn a_locally_queued_line_is_not_an_acknowledgment_and_the_retry_reuses_the_id() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder::default();
    *exec.bus_queues.borrow_mut() = true;
    assert!(pass(dir.path(), &exec)[0]
        .1
        .contains("replan_bus_unacknowledged"));
    *exec.bus_queues.borrow_mut() = false;
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
    let ids: Vec<String> = exec
        .calls
        .borrow()
        .iter()
        .filter(|c| c.starts_with("Bus send --msg-id "))
        .map(|c| c.split(' ').nth(3).unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], ids[1]);
    // Acknowledged now: no third send.
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
    assert_eq!(exec.count("Bus send"), 2);
}

/// A later round that never produced a verdict, or was voided, hides nothing.
#[test]
fn findings_come_from_the_latest_validated_round_of_the_pr() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path()); // rounds 1-3, five HIGH each
                                            // A valid verdict with distinct findings: only the void filter keeps it out.
    let verdict = dir.path().join("voided-verdict.json");
    std::fs::write(
        &verdict,
        json!({"writer_run_id":"run-r4", "item_key":"p:I", "pr":"https://forge/p/1",
            "verdict":"REQUEST_CHANGES", "findings":[{"severity":"MED", "confirmed":true,
            "clear_fix":true, "text":"from the voided attempt"}]})
        .to_string(),
    )
    .unwrap();
    let add = |id: &str, round: u64, status, extra: Value, file: PathBuf| {
        let mut base = json!({"role":"implement", "item_key":"p:I", "round_pr":"https://forge/p/1",
            "writer_round":round, "round_verdict_file":file});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        crate::runs::create(dir.path(), id, "fixture", base, status)
            .ok()
            .unwrap();
    };
    use pg_worker_core::run::record::Status;
    add(
        "run-r4",
        4,
        Status::Failed,
        json!({"round_void":true}),
        verdict,
    );
    add(
        "run-r5",
        5,
        Status::Completed,
        json!({}),
        dir.path().join("missing.json"),
    );
    let found = last_round_findings(dir.path(), "p:I", Some("https://forge/p/1"))
        .ok()
        .unwrap();
    assert_eq!(found, vec!["HIGH t"; 5]);
    assert!(
        last_round_findings(dir.path(), "p:I", Some("https://forge/p/2"))
            .ok()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_batch_replan_uses_the_keeper_item_and_leaves_the_pr_open() {
    let dir = tempfile::tempdir().unwrap();
    let pr = "https://forge/p/1";
    replan::enqueue_stall(dir.path(), "p:LEDGER", "p:I", pr, 1, "no_progress")
        .ok()
        .unwrap();
    let exec = Recorder::default();
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
    assert_eq!(exec.count("Keeper --json show p:I"), 1);
    assert_eq!(exec.count("Keeper --json show p:LEDGER"), 0);
    assert_eq!(exec.count("Gh pr close"), 0);
    assert_eq!(
        replan::stall_status(dir.path(), "p:LEDGER", pr, 1).ok(),
        Some(Some(true))
    );
}

#[test]
fn command_port_settles_only_the_supplied_keeper_epoch() {
    struct Release {
        reply: Result<String, &'static str>,
    }
    impl Exec for Release {
        fn run(&self, tool: Tool, args: &[String]) -> Result<String, ToolError> {
            if tool == Tool::KeeperLiveClaim {
                assert_eq!(args, ["p:I"]);
                return Err(parameter("Keeper read unavailable"));
            }
            assert_eq!(tool, Tool::KeeperRelease(7, None));
            assert_eq!(args, ["--json", "release", "--", "p:I"]);
            self.reply.clone().map_err(parameter)
        }
    }
    for (reply, settles) in [
        (Ok(r#"{"key":"p:I"}"#.into()), true),
        (Ok(r#"{"key":"p:OTHER"}"#.into()), false),
        (
            Err("replan_keeper_release_refused: epoch_stale: epoch 7 != current 99"),
            true,
        ),
        (
            Err("replan_keeper_release_refused: epoch_stale: epoch 7 != current 6"),
            false,
        ),
        (
            Err("replan_keeper_release_refused: bad_state: p:I is open, not claimed"),
            true,
        ),
        (
            Err("replan_keeper_release_refused: bad_state: p:I is in_review, not claimed"),
            false,
        ),
        (
            Err("replan_keeper_release_refused: bad_state: p:OTHER is open, not claimed"),
            false,
        ),
        (
            Err(
                "replan_keeper_release_refused: forbidden: only the claimant or router may release",
            ),
            false,
        ),
        (Err("replan_keeper_failed: keeper unreachable"), false),
    ] {
        let exec = Release { reply };
        let ports = CommandPorts {
            exec: &exec,
            state: Path::new("unused"),
        };
        assert_eq!(ports.release_claim("p:I", 7, None, None).is_ok(), settles);
    }
}

/// A refused return reads the replacement claim without writing to it.
#[test]
fn command_port_settles_a_return_after_reassignment() {
    struct Reassigned {
        current: Value,
        refusal: &'static str,
        run: Option<&'static str>,
        calls: std::cell::RefCell<Vec<Tool>>,
    }
    impl Exec for Reassigned {
        fn run(&self, tool: Tool, args: &[String]) -> Result<String, ToolError> {
            self.calls.borrow_mut().push(tool.clone());
            match tool {
                Tool::KeeperRelease(7, ref run) if run.as_deref() == self.run => {
                    assert_eq!(args, ["--json", "release", "--", "p:I"]);
                    Err(parameter(format!("{RELEASE_REFUSED}{}", self.refusal)))
                }
                Tool::KeeperLiveClaim if args == ["p:I"] => Ok(self.current.to_string()),
                _ => panic!("unexpected command {tool:?} {args:?}"),
            }
        }
    }
    let holder_refusal = "forbidden: only the claimant or router may release";
    let run_refusal = "forbidden: p:I: run_id does not own this claim epoch";
    let locked = "locked: fixture lock";
    let review = "bad_state: p:I is in_review, not claimed";
    let open = "bad_state: p:I is open, not claimed";
    let bound = Some("run-original");
    for (run, epoch, state, holder, refusal, settled) in [
        (bound, 8, "claimed", "fixture-other", holder_refusal, true),
        (None, 8, "claimed", "fixture-other", holder_refusal, false),
        (bound, 7, "claimed", "fixture-other", holder_refusal, true),
        (
            bound,
            7,
            "claimed",
            "fixture-spawner",
            holder_refusal,
            false,
        ),
        (bound, 7, "claimed", "fixture-spawner", run_refusal, false),
        (bound, 7, "in_review", "fixture-spawner", run_refusal, false),
        (bound, 7, "open", "", holder_refusal, true),
        (bound, 8, "claimed", "fixture-other", locked, true),
        (bound, 7, "in_review", "fixture-spawner", locked, false),
        (bound, 7, "done", "fixture-spawner", locked, true),
        (bound, 7, "cancelled", "fixture-spawner", locked, true),
        (None, 8, "claimed", "fixture-other", locked, false),
        (bound, 8, "claimed", "fixture-other", review, true),
        (bound, 7, "in_review", "fixture-spawner", review, false),
        (bound, 6, "open", "", open, false),
        (bound, 7, "open", "", open, true),
    ] {
        let current = json!({"key":"p:I","state":state,"epoch":epoch,"claimed_by":holder});
        let exec = Reassigned {
            current: current.clone(),
            refusal,
            run,
            calls: Default::default(),
        };
        let ports = CommandPorts {
            exec: &exec,
            state: Path::new("unused"),
        };
        let saved_holder = run.map(|_| "fixture-spawner");
        assert_eq!(
            ports.release_claim("p:I", 7, run, saved_holder).is_ok(),
            settled
        );
        let mut calls = vec![Tool::KeeperRelease(7, run.map(str::to_owned))];
        if run.is_some() {
            calls.push(Tool::KeeperLiveClaim);
        }
        assert_eq!(*exec.calls.borrow(), calls);
        assert_eq!(exec.current, current);
    }
}

/// Changing the serving login leaves a refused return pending while the old lease may exist.
#[test]
fn command_port_keeps_a_refused_return_pending_after_login_change() {
    struct Rotated(bool);
    impl Exec for Rotated {
        fn run(&self, tool: Tool, args: &[String]) -> Result<String, ToolError> {
            match tool {
                Tool::KeeperRelease(7, _) => Err(parameter(format!(
                    "{RELEASE_REFUSED}forbidden: only the claimant or router may release"
                ))),
                Tool::KeeperLiveClaim if self.0 => Ok(json!({
                    "key":"p:I","state":"claimed","epoch":7,"claimed_by":"fixture-original"
                })
                .to_string()),
                Tool::KeeperLiveClaim => Err(parameter("Keeper read failed")),
                Tool::Keeper if args == ["--json", "whoami"] => {
                    Ok(r#"{"name":"fixture-rotated","role":"spawner"}"#.into())
                }
                _ => panic!("unexpected command {tool:?} {args:?}"),
            }
        }
    }
    for live_read in [false, true] {
        let ports = CommandPorts {
            exec: &Rotated(live_read),
            state: Path::new("unused"),
        };
        assert!(ports
            .release_claim("p:I", 7, Some("run-original"), Some("fixture-original"))
            .is_err());
    }
}

/// The generated slice definitions are the golden file `tests/fixtures/replan_slice_definition.json`;
/// `tests/test_replan_slice_definition.py` feeds the same file to the real keeper store.
#[test]
fn the_generated_slice_definitions_match_the_golden_file_the_keeper_test_uses() {
    let dir = tempfile::tempdir().unwrap();
    replan::tests::refused_run(dir.path());
    let exec = Recorder::default();
    assert_eq!(pass(dir.path(), &exec)[0].1, "done");
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/replan_slice_definition.json");
    let items = json!({"items":exec.defined.borrow().clone()});
    for item in items["items"].as_array().unwrap() {
        assert_eq!(item["slice_parent"], item["under"]);
    }
    if std::env::var_os("PG_WRITE_GOLDEN").is_some() {
        std::fs::write(
            &golden,
            serde_json::to_string_pretty(&items).unwrap() + "\n",
        )
        .unwrap();
    }
    let want: Value = serde_json::from_slice(&std::fs::read(&golden).unwrap()).unwrap();
    assert_eq!(items, want);
}
