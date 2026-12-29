//! Restore exact native evidence from successfully saved batch rows.
use super::{native_writer, Actions};
use pg_worker_core::batch_steps::{
    BatchSteps, CiClass, Claim, Classification, ResultOf, Step, Verdict,
};
use serde_json::json;

impl Actions {
    pub(super) fn restore_checkpoint(&mut self, steps: &BatchSteps) -> Result<(), String> {
        let mut latest_review = None;
        for row in &steps.rows {
            match &row.step {
                Step::Claim {
                    result: ResultOf::Completed { output },
                    ..
                } => {
                    self.claim = Some(Claim {
                        claim: output.claim.clone(),
                    });
                }
                Step::Worktree {
                    result: ResultOf::Completed { .. },
                    ..
                } => {
                    self.record["base_admitted"] = json!(true);
                }
                Step::Write {
                    result: ResultOf::Completed { output },
                    ..
                } if self.record["session_id"] != output.session => {
                    return Err("native writer session differs from the batch checkpoint".into());
                }
                Step::Review {
                    head,
                    result: ResultOf::Completed { output },
                    ..
                } => {
                    let receipt = self.load_review(head, &output.review, output.verdict)?;
                    if matches!(output.verdict, Verdict::RequestChanges) {
                        self.counts.push(native_writer::high_med(
                            receipt["text"].as_str().unwrap_or(""),
                        ));
                        self.previous_review = Some(receipt.clone());
                    } else {
                        self.previous_review = None;
                    }
                    latest_review = Some(receipt);
                }
                Step::CiClass {
                    head,
                    pr,
                    result: ResultOf::Completed { output },
                    ..
                } => {
                    self.green = Some((
                        head.clone(),
                        *pr,
                        CiClass {
                            classification: output.classification,
                            run: output.run,
                            attempt: output.attempt,
                        },
                    ));
                    self.terminal_replay = matches!(output.classification, Classification::Red);
                }
                Step::TrainJoin {
                    result: ResultOf::Completed { .. },
                    ..
                } => self.terminal_replay = true,
                _ => {}
            }
        }
        if self.terminal_replay {
            return Ok(());
        }
        if let Some(review) = latest_review {
            self.record["review"] = review;
        }
        let _guard = crate::writer_control::mutation_guard(&self.host.record_path)?;
        self.activate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_writer_host::{batch_services::Services, Host};
    use pg_spawnd::batch_steps_cli::Args;
    use std::fs;

    #[test]
    fn native_review_replay_keeps_the_original_session_and_refuses_a_different_receipt() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("runs/run-fixture");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("record.json");
        let steps = directory.join("steps.json");
        let cwd = directory.join("worktree");
        let base = "1".repeat(40);
        let head = "2".repeat(40);
        let brief = root.path().join("brief.md");
        let receipt = json!({"run_id":"run-review","head":head,"verdict":"REQUEST_CHANGES",
            "text":"HIGH fixture.rs:1 - retain the original writer session"});
        let record = json!({"run_id":"run-fixture","run_kind":"native-codex","host":"fixture",
            "status":"running","role":"implement","repo":root.path(),"cwd":cwd,"tool_path":"/usr/bin:/bin",
            "base_ref":"refs/heads/main","batch_steps_file":steps,"session_id":"writer-session",
            "batch_review_receipts":{"run-review":receipt}});
        let host = Host::from_request(&json!({"prompt":"fixture"}), &record, path).unwrap();
        let args = Args {
            repo: root.path().into(),
            batch_key: "fixture".into(),
            items: vec!["demo:ONE".into()],
            base: base.clone(),
            brief: brief.clone(),
            steps,
            request: directory.join("native-request.json"),
            ci_class_command: root.path().join("ci"),
            train_join_command: root.path().join("train"),
        };
        let services = Services {
            repo: "demo/repo".into(),
            batch: args.batch_key.clone(),
            base: base.clone(),
            run_id: "run-fixture".into(),
            repo_dir: args.repo.clone(),
            tool_path: "/usr/bin:/bin".into(),
            claim_path: directory.join("claim.json"),
            ci: args.ci_class_command.clone(),
            train: args.train_join_command.clone(),
        };
        let mut actions = Actions::new(host, record, services, &args, "lane/fixture".into());
        let done = |payload| json!({"status":"completed","output":payload});
        let rows = [
            json!({"type":"claim","items":args.items,"result":done(json!({"claim":"claim-fixture"}))}),
            json!({"type":"worktree","claim":"claim-fixture","base":base,"result":done(json!({"worktree":cwd}))}),
            json!({"type":"write","worktree":cwd,"brief":brief,"result":done(json!({"head":head,"session":"writer-session"}))}),
            json!({"type":"fast_checks","head":head,"result":done(json!({"stamp":"stamp-fixture"}))}),
            json!({"type":"review","head":head,"stamp":"stamp-fixture","result":done(json!({"verdict":"request_changes","review":"run-review"}))}),
        ].into_iter().enumerate().map(|(index, step)| json!({"step":step,"stage":{
            "step_index":index,"attempt":1,"started_at_ms":index,"ended_at_ms":index}})).collect::<Vec<_>>();
        let saved: BatchSteps = serde_json::from_value(
            json!({"version":1,"repo":"demo/repo","batch_key":"fixture","rows":rows}),
        )
        .unwrap();
        saved.validate().unwrap();
        actions.restore_checkpoint(&saved).unwrap();
        assert_eq!(actions.record["session_id"], "writer-session");
        assert_eq!(actions.previous_review, Some(receipt));
        assert_eq!(actions.counts, [1]);

        actions.record["batch_review_receipts"]["run-review"]["head"] = json!(base);
        assert!(actions
            .restore_checkpoint(&saved)
            .unwrap_err()
            .contains("review receipt differs"));
        actions.record["session_id"] = json!("other-session");
        assert!(actions
            .restore_checkpoint(&saved)
            .unwrap_err()
            .contains("session differs"));
    }
}

#[cfg(test)]
mod vote_recovery_tests {
    use super::super::{commands, tests::git, vote, vote_tests::*};
    use pg_spawnd::step_runner::StepActions;
    use pg_worker_core::{review_split::digest, run::lifecycle};
    use serde_json::{json, Value};
    use std::{fs, thread};

    /// Unrelated run publications and owner reads proceed during a delayed vote probe.
    #[test]
    fn delayed_vote_git_probe_leaves_the_lifecycle_journal_free() {
        exercise(true, |state, actions, head, stamp| {
            use pg_worker_core::executable_test_support::write_private_executable;
            use std::time::{Duration, Instant};
            let steps = accepted_review(actions, head, stamp);
            let path = actions.host.record_path.with_file_name("delayed");
            let tools = state.join("vote-tools");
            fs::create_dir(&tools).unwrap();
            write_private_executable(tools.join("git"), format!(
                "#!/bin/sh\ncase \"$*\" in *--git-common-dir*) touch '{}'; sleep 2;; esac\nexec /usr/bin/git \"$@\"\n",
                path.display()
            ));
            actions.host.tool_path = format!("{}:{}", tools.display(), actions.host.tool_path);
            let other = state.join("runs/run-other/record.json");
            lifecycle::publish(
                state,
                &other,
                &json!({"run_id":"run-other","status":"running"}),
            )
            .unwrap();
            let cwd = actions.host.cwd.clone();
            let before = commands::read_record(&actions.host.record_path).unwrap();
            let host = &mut actions.host;
            thread::scope(|scope| {
                let worker = scope.spawn(move || vote::project(host, &before, &steps));
                let deadline = Instant::now() + Duration::from_secs(10);
                while !path.exists() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                assert!(path.is_file(), "vote never reached the delayed probe");
                lifecycle::try_update(state, &other, |row| {
                    let mut done = row.clone();
                    done["status"] = json!("completed");
                    Ok(Some(done))
                })
                .unwrap();
                assert!(lifecycle::page(state, 0).unwrap()["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["run_id"] == "run-other" && row["status"] == "completed"));
                assert!(
                    !worker.is_finished(),
                    "unrelated progress must precede vote publication"
                );
                git(&cwd, &["update-ref", "refs/remotes/origin/main", head]);
                let error = worker.join().unwrap().unwrap_err();
                assert!(error.contains("base_stale"), "{error}");
            });
            assert!(owned(state).is_null());
            assert_eq!(actions.host.reviews_started, 0);
        });
    }

    /// A vote write failure leaves a warning and the successful batch outcome.
    #[test]
    fn vote_write_permission_failure_keeps_the_terminal_outcome() {
        use pg_worker_core::executable_test_support::write_executable_with_mode;
        exercise(true, |state, actions, head, stamp| {
            let steps = accepted_review(actions, head, stamp);
            let lock = state.join("runs").join(WRITER).join("chain/lock");
            write_executable_with_mode(&lock, b"", 0o400);
            actions.after_checkpoint(&steps);
            let finished = actions.finish(0, None);
            write_executable_with_mode(&lock, b"", 0o600);
            finished.unwrap();
            assert!(owned(state).is_null());
            let page = lifecycle::page(state, 0).unwrap();
            let rows = page["rows"].as_array().unwrap();
            let warnings: Vec<_> = rows
                .iter()
                .filter_map(|row| row["vote_write_warning"].as_str())
                .collect();
            assert_eq!(warnings.len(), 2); // The warning event and the terminal snapshot.
            assert_eq!(warnings[0], warnings[1]);
            assert!(warnings[0].contains("Permission denied"), "{warnings:?}");
            assert_eq!(rows.last().unwrap()["status"], "completed");
            let binding = actions.steps.with_file_name("batch-steps-inputs.json");
            let saved = fs::read(&binding).unwrap();
            let mut future: Value = serde_json::from_slice(&saved).unwrap();
            future["steps_sha256"] = json!(digest(b"the next checkpoint"));
            save(&binding, &future);
            crate::records::reconcile_supervisors(state);
            assert!(owned(state).is_null());
            fs::write(&binding, saved).unwrap();
            let intent = actions.steps.with_file_name("batch-steps-intent.json");
            save(&intent, &json!({"step":"push","step_index":5,"attempt":1}));
            crate::records::reconcile_supervisors(state);
            assert_eq!(owned(state)["state"], "refused");
            assert_eq!(commands::read_record(&intent).unwrap()["step"], "push");
            let cursor = lifecycle::page(state, 0).unwrap()["next_cursor"].clone();
            crate::records::reconcile_supervisors(state);
            assert_eq!(lifecycle::page(state, 0).unwrap()["next_cursor"], cursor);
        });
    }

    /// The recovery scan uses only the admitted request bytes, even through a state alias.
    #[test]
    fn terminal_vote_checks_request_digest_and_canonical_state() {
        exercise(true, |state, actions, head, stamp| {
            accepted_review(actions, head, stamp);
            let path = &actions.host.record_path;
            let mut cancelled = commands::read_record(path).unwrap();
            cancelled["status"] = json!("cancelled");
            cancelled["reason"] = json!("operator cancelled");
            cancelled["ended"] = json!(2);
            let request = path.with_file_name("native-request.json");
            let saved = fs::read(&request).unwrap();
            cancelled["native_request_sha256"] = json!(digest(&saved));
            lifecycle::publish_cancellation_projection(path, &cancelled).unwrap();
            let mut modified: Value = serde_json::from_slice(&saved).unwrap();
            modified["prompt"] = json!("changed after admission");
            save(&request, &modified);
            crate::records::reconcile_supervisors(state);
            assert!(owned(state).is_null());

            fs::write(request, saved).unwrap();
            let alias = state.join("alias");
            std::os::unix::fs::symlink(state, &alias).unwrap();
            crate::records::reconcile_supervisors(&alias);
            assert_eq!(owned(state)["state"], "refused");
        });
    }

    /// An all-gap split refusal keeps a bound seat reference and counts, with no review bodies.
    #[test]
    fn all_gap_noreview_retains_bound_seat_evidence() {
        exercise(true, |state, actions, head, stamp| {
            let run = json!({"head":head,"verdict":"no_verdict","reason":"NOREVIEW",
            "review_parts_receipt":{},"unfilled_scopes":1,"seats":[
                {"run_id":"run-unbound","verdict":"no_verdict"},
                {"head":head,"run_id":REVIEW,"served_family":"anthropic","verdict":"no_verdict",
                    "reason":"review_tests_unavailable","text":"FINDING: MED synthetic"}
            ]});
            ready(&pending(actions, head), &run);
            failed_review(actions, head, stamp);
            let refused = owned(state);
            assert_eq!(refused["reason"], "NOREVIEW");
            assert_eq!(refused["summary"]["review_run_id"], REVIEW);
            assert_eq!(
                refused["summary"]["review_sha256"],
                digest(run.to_string().as_bytes())
            );
            assert_eq!(refused["summary"]["reader_families"]["anthropic"]["med"], 1);
            assert!(actions.record["batch_review_refusal"]["seats"].is_null());
        });
    }

    /// An in-flight acceptance snapshot cannot overwrite a durable terminal vote.
    #[test]
    fn stale_projector_cannot_replace_the_terminal_refusal() {
        exercise(true, |state, actions, head, stamp| {
            let steps = accepted_review(actions, head, stamp);
            let before = commands::read_record(&actions.host.record_path).unwrap();
            let path = &actions.host.record_path;
            let mut cancelled = before.clone();
            cancelled["status"] = json!("cancelled");
            cancelled["reason"] = json!("operator cancelled");
            cancelled["ended"] = json!(2);
            lifecycle::publish_cancellation_projection(path, &cancelled).unwrap();
            vote::reconcile_terminal_vote(path);
            let refused = owned(state);
            assert_eq!(refused["state"], "refused");
            let error = vote::project(&actions.host, &before, &steps).unwrap_err();
            assert!(error.contains("writer record changed"));
            assert_eq!(owned(state), refused);
        });
    }

    /// A controller-visible waiting vote is refused after an external cancellation.
    #[test]
    fn cancelled_batch_reconciles_its_waiting_vote() {
        exercise(true, |state, actions, head, stamp| {
            let pending = pending(actions, head);
            ready(
                &pending,
                &json!({"head":head,"run_id":"run-none","verdict":"no_verdict","reason":"NOREVIEW"}),
            );
            failed_review(actions, head, stamp);
            let refused = owned(state);
            assert_eq!(refused["state"], "refused");
            assert_eq!(refused["reason"], "NOREVIEW");
            assert_eq!(refused["summary"]["review_run_id"], "run-none");
            assert!(refused["summary"]["review_sha256"].is_string());
            save(
                &pending,
                &json!({"head":head,"run_id":REVIEW,"expected_end":4102444800_u64}),
            );
            save(
                &state.join("runs").join(REVIEW).join("record.json"),
                &json!({"run_id":REVIEW,"head_sha":head,"status":"running"}),
            );
            failed_review(actions, head, stamp);
            assert_eq!(owned(state)["state"], "waiting");
            let path = &actions.host.record_path;
            let mut record = crate::native_writer_host::commands::read_record(path).unwrap();
            record["status"] = json!("cancelled");
            record["reason"] = json!("operator cancelled");
            record["ended"] = json!(2);
            lifecycle::publish_cancellation_projection(path, &record).unwrap();
            vote::reconcile_terminal_vote(path);
            assert_eq!(owned(state)["state"], "refused");
            assert_eq!(owned(state)["reason"], "operator cancelled");
        });
    }
}
