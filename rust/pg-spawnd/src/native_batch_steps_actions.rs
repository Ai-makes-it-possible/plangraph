//! Adapt the native writer and review seat to the saved batch runner.
#[path = "native_batch_steps_replay.rs"]
mod replay;

use super::{
    batch_services::Services,
    commands,
    native_writer::{self, stage, DiskSample, Driver},
    Host,
};
use pg_spawnd::{
    batch_steps_cli::Args,
    step_runner::StepActions,
    step_runner_shell::{CommandRunner, ShellConfig, ShellSteps},
};
use pg_worker_core::{
    batch_steps::{
        BatchSteps, CiClass, Claim, FastChecks, Fix, Push, Review, TrainJoin, Verdict, Worktree,
        Write,
    },
    run::record::valid_run_id,
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

struct AdmittedTools(String);

impl CommandRunner for AdmittedTools {
    fn run(&mut self, dir: &Path, argv: &[String]) -> Result<String, String> {
        let (program, args) = argv.split_first().ok_or("empty batch command")?;
        let mut cmd = Command::new(program);
        cmd.current_dir(dir)
            .args(args)
            .env("PATH", &self.0)
            .env_remove("GH_REPO")
            // A batch push holds the control lock: its hook never waits there for a lease.
            .env(pg_worker_core::cargo_lease_wait::BOUND_ENV, "0");
        let (code, stdout, stderr) = crate::adapter::run_command(cmd, Duration::from_secs(120))
            .map_err(|error| error.into_error_data().message.into_owned())?;
        if code != 0 {
            return Err(format!("{program} exited {code}: {stderr}"));
        }
        String::from_utf8(stdout).map_err(|error| error.to_string())
    }
}

pub(super) struct Actions {
    host: Host,
    record: Value,
    services: Services,
    shell: ShellSteps<AdmittedTools>,
    steps: PathBuf,
    items: Vec<String>,
    claim: Option<Claim>,
    previous_review: Option<Value>,
    counts: Vec<u64>,
    green: Option<(String, u64, CiClass)>,
    terminal_replay: bool,
}

impl Actions {
    pub(super) fn new(
        host: Host,
        mut record: Value,
        services: Services,
        args: &Args,
        branch: String,
    ) -> Self {
        // A restart reports its own terminal row: advance the resume number exactly as
        // `native_writer_commands::reopen` does, so the writer ledger accepts the new row.
        if record["batch_steps_file"].is_string() {
            let next = record["resume_number"]
                .as_u64()
                .unwrap_or(0)
                .saturating_add(1);
            record["resume_number"] = json!(next);
        }
        let shell = ShellSteps {
            config: ShellConfig {
                repo_dir: host.repo.clone(),
                worktree_dir: host.cwd.clone(),
                branch,
                checks: Vec::new(),
                pr_title: args.batch_key.clone(),
                pr_body: format!("Items: {}", args.items.join(", ")),
            },
            runner: AdmittedTools(host.tool_path.clone()),
        };
        Self {
            host,
            record,
            services,
            shell,
            steps: args.steps.clone(),
            items: args.items.clone(),
            claim: None,
            previous_review: None,
            counts: Vec::new(),
            green: None,
            terminal_replay: false,
        }
    }

    /// Check the start floor on both sides of checkout creation using the supplied sampler.
    fn worktree_with_disk(
        &mut self,
        claim: &str,
        base: &str,
        mut disk_free: impl FnMut(&mut Host) -> Result<DiskSample, String>,
    ) -> Result<Worktree, String> {
        if self.claim.as_ref().is_none_or(|saved| saved.claim != claim) {
            return Err("worktree step requested another batch claim".into());
        }
        self.renew()?;
        let sample = disk_free(&mut self.host)?;
        self.require_disk(sample)?;
        let _guard = crate::writer_control::mutation_guard(&self.host.record_path)?;
        self.host.prepare_at(Some(base))?;
        // Worktree creation can consume disk after admission, exactly as in the native driver.
        let sample = disk_free(&mut self.host)?;
        self.require_disk(sample)?;
        self.record["base_admitted"] = json!(true);
        self.record["admitted_base_sha"] = json!(base);
        self.host.save(&self.record)?;
        Ok(Worktree {
            worktree: self
                .host
                .cwd
                .to_str()
                .ok_or("worktree path is not UTF-8")?
                .into(),
        })
    }

    /// Apply the start floor; a refusal stays in the record that the step's end saves.
    fn require_disk(&mut self, sample: DiskSample) -> Result<(), String> {
        let admitted = sample.require(native_writer::DISK_FLOOR_GB);
        let refused = |reason: &str| reason.starts_with("disk_low:");
        if let Err(reason) = &admitted {
            self.record["reason"] = json!(reason);
        } else if self.record["reason"].as_str().is_some_and(refused) {
            // An admitted retry leaves no refusal of an earlier try behind.
            if let Some(record) = self.record.as_object_mut() {
                record.remove("reason");
            }
        }
        admitted
    }

    fn renew(&self) -> Result<(), String> {
        self.services.renew(
            &self.items,
            self.claim.as_ref().ok_or("batch claim unavailable")?,
        )
    }

    fn clean_head(&mut self, expected: Option<&str>) -> Result<String, String> {
        let head = self.host.head()?;
        if expected.is_some_and(|expected| expected != head)
            || !self
                .host
                .git(&["status", "--porcelain", "--untracked-files=all"])?
                .is_empty()
        {
            return Err("native worktree differs from the clean batch head".into());
        }
        Ok(head)
    }

    fn stamp(&mut self, head: &str, claimed: Option<&str>) -> Result<String, String> {
        let path = pg_worker_core::worktree::fast_check_stamp(&self.host.cwd, head)
            .map_err(|error| error.to_string())?;
        let green = std::fs::read_to_string(&path)
            .is_ok_and(|text| pg_worker_core::fast_check_stamp::text_is_green(&text, head));
        if claimed.is_some_and(|value| Path::new(value) != path)
            || !green
            || !self.host.stamped(head)
        {
            return Err("batch head has no matching green fast-check stamp".into());
        }
        path.into_os_string()
            .into_string()
            .map_err(|_| "fast-check stamp path is not UTF-8".into())
    }

    fn turn(&mut self, session: Option<&str>, prompt: &str) -> Result<(String, String), String> {
        let actual = native_writer::batch_turn(&mut self.host, &mut self.record, session, prompt)
            .map_err(|(_, reason)| reason)?;
        let head = self.clean_head(None)?;
        if actual.is_empty()
            || session.is_some_and(|expected| actual != expected)
            || !self.host.has_commits_beyond(&self.services.base, &head)?
        {
            return Err(
                "native turn failed to return the bound session and a committed head".into(),
            );
        }
        self.record["session_id"] = json!(actual);
        self.record["final_head"] = json!(head);
        self.host.save(&self.record)?;
        Ok((actual, head))
    }

    fn load_review(&self, head: &str, id: &str, verdict: Verdict) -> Result<Value, String> {
        let receipt = &self.record["batch_review_receipts"][id];
        let expected = match verdict {
            Verdict::Accept => "ACCEPT",
            Verdict::RequestChanges => "REQUEST_CHANGES",
        };
        if receipt["run_id"] != id || receipt["head"] != head || receipt["verdict"] != expected {
            return Err("native review receipt differs from the batch checkpoint".into());
        }
        Ok(receipt.clone())
    }

    fn save_review(&mut self, run: Value, verdict: Verdict) {
        if matches!(verdict, Verdict::RequestChanges) {
            self.counts
                .push(native_writer::high_med(run["text"].as_str().unwrap_or("")));
            self.previous_review = Some(run.clone());
        } else {
            self.previous_review = None;
        }
        native_writer::record_review(&mut self.record, run);
    }

    /// One review run. `base_stale` means `origin/main` (or the review basis) moved after the
    /// saved fast checks; re-run fast checks to publish a new stamp and basis, then retry,
    /// as `native_writer::writer_attempt`'s base retry does. The first run plus these retries
    /// stay within `REVIEW_TRIES` reviews in total, and every stale report is saved as
    /// `review_base_retry`.
    fn review_run(&mut self, head: &str, stamp: &str) -> Result<Value, String> {
        let mut run = self.host.review(head, self.previous_review.as_ref())?;
        for _ in 1..native_writer::REVIEW_TRIES {
            if run["status"] != "base_stale" {
                return Ok(run);
            }
            self.record["review_base_retry"] = run.clone();
            let refreshed = self.fast_checks(head)?.stamp;
            if refreshed != stamp {
                return Err("base_stale retry moved the fast-check stamp".into());
            }
            self.stamp(head, Some(stamp))?;
            run = self.host.review(head, self.previous_review.as_ref())?;
        }
        if run["status"] == "base_stale" {
            self.record["review_base_retry"] = run.clone();
            return Err(run["reason"]
                .as_str()
                .unwrap_or("base_stale: native review basis changed after fast checks")
                .to_owned());
        }
        Ok(run)
    }

    fn activate(&mut self) -> Result<(), String> {
        native_writer::clear_ended(&mut self.record, native_writer::SAVED_REOPEN_FIELDS);
        commands::mark_process(&mut self.record);
        self.record["batch_steps_file"] = json!(self.steps);
        self.record["base_sha"] = json!(self.services.base);
        self.record["admitted_base_sha"] = self.record["base_sha"].clone();
        self.record["status"] = json!("running");
        self.record["effort"] = json!(self.host.effort);
        self.record["requested_model"] = json!(super::WRITER_MODEL);
        self.record["manifest"] = json!({"name":self.host.run_id, "host":self.record["host"],
            "worktree":self.host.cwd, "brief":self.host.brief, "effort":self.host.effort, "try_count":1});
        self.host.save(&self.record)
    }
}

impl StepActions for Actions {
    fn restore(&mut self, steps: &BatchSteps) -> Result<(), String> {
        self.restore_checkpoint(steps)
    }

    /// Save the terminal outcome and the last head observed in the writer checkout.
    fn finish(&mut self, code: i32) -> Result<(), String> {
        if self.terminal_replay && self.record["exit_code"] == code {
            return Ok(());
        }
        self.record["exit_code"] = json!(code);
        if let Ok(head) = self.host.head() {
            self.record["final_head"] = json!(head);
        }
        if code == 0 && self.review_wait().is_some() {
            self.record["status"] = json!("waiting");
            self.record["status_line"] = json!("DEFERRED");
            return self.host.save(&self.record);
        }
        self.record["status"] = json!(if code == 0 { "completed" } else { "failed" });
        self.record["ended"] = json!(pg_worker_core::run::finalize::now());
        self.host.save(&self.record)
    }

    fn claim(&mut self, items: &[String]) -> Result<Claim, String> {
        let claim = self.services.claim(items)?;
        self.claim = Some(Claim {
            claim: claim.claim.clone(),
        });
        Ok(claim)
    }

    /// Admit a worktree using the host's available disk space.
    fn worktree(&mut self, claim: &str, base: &str) -> Result<Worktree, String> {
        self.worktree_with_disk(claim, base, Host::disk_free)
    }

    fn write(&mut self, worktree: &str, _: &str) -> Result<Write, String> {
        self.renew()?;
        let base = self.services.base.clone();
        if Path::new(worktree) != self.host.cwd {
            return Err("write requested another worktree".into());
        }
        self.clean_head(Some(&base))?;
        let brief = self.host.brief.clone();
        let skill = self.host.skill(crate::role_header::skill_name(&brief)).ok();
        let prompt = crate::role_header::compose("codex", &brief, skill.as_deref());
        let (session, head) = self.turn(None, &prompt)?;
        Ok(Write { head, session })
    }

    /// Record the check milestone after verifying the exact head's green stamp.
    fn fast_checks(&mut self, head: &str) -> Result<FastChecks, String> {
        self.renew()?;
        self.clean_head(Some(head))?;
        let basis = self
            .host
            .prepare_review(head)?
            .ok_or("native review basis unavailable")?;
        if basis.base != self.services.base
            || basis.head != head
            || basis.already_on_main
            || basis.mode == "conflict"
        {
            return Err("native review basis differs from the active batch".into());
        }
        let checked = self.host.fast_checks(head);
        // A check program that ran and failed has ended too: the writer is no longer unbuilt.
        if self.host.check_ended(head) {
            self.record["first_check_ended"] = json!(true);
            self.host.save(&self.record)?;
        }
        checked?;
        let stamp = self.stamp(head, None)?;
        self.record["review_base"] = json!(basis);
        self.record["final_head"] = json!(head);
        self.record["fast_checks"] = json!({"head":head,"status":"passed","review_base":basis});
        stage::reached(&mut self.record, stage::Reached::GatesPassed, head);
        self.host.save(&self.record)?;
        Ok(FastChecks { stamp })
    }

    /// Save the exact-head verdict and its milestone together.
    fn review(&mut self, head: &str, stamp: &str) -> Result<Review, String> {
        self.record
            .as_object_mut()
            .unwrap()
            .remove("batch_review_wait");
        self.renew()?;
        self.clean_head(Some(head))?;
        self.stamp(head, Some(stamp))?;
        let run = self.review_run(head, stamp)?;
        if run["status"] == "deferred_to_batch_seat" {
            self.record["batch_review_wait"] = run;
            return Err("waiting for a review seat".into());
        }
        let id = run["run_id"]
            .as_str()
            .filter(|id| valid_run_id(id))
            .ok_or("native review did not return a run receipt")?
            .to_owned();
        if run["head"] != head {
            return Err("native review returned another head".into());
        }
        let verdict = match run["verdict"].as_str() {
            Some("ACCEPT") => Verdict::Accept,
            Some("REQUEST_CHANGES")
                if run["text"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty()) =>
            {
                Verdict::RequestChanges
            }
            _ => return Err("native reviewer did not provide an exact, actionable verdict".into()),
        };
        self.record["batch_review_receipts"][&id] = run.clone();
        if matches!(verdict, Verdict::RequestChanges) {
            let text = run["text"].as_str().ok_or("missing review findings")?;
            native_writer::rounds::observe(
                &mut self.host,
                &mut self.record,
                head,
                "review_finding",
                native_writer::high_med(text),
                text,
            )?;
        }
        self.save_review(run, verdict);
        stage::reached(&mut self.record, stage::Reached::Reviewed, head);
        self.host.save(&self.record)?;
        Ok(Review {
            verdict,
            review: id,
        })
    }

    /// Report availability to the runner without recording a failed review attempt.
    fn review_wait(&self) -> Option<(&str, f64)> {
        let wait = &self.record["batch_review_wait"];
        Some((wait["reason"].as_str()?, wait["next_try"].as_f64()?))
    }

    fn fix(&mut self, head: &str, session: &str, review: &str) -> Result<Fix, String> {
        self.renew()?;
        native_writer::verify_round_head(&mut self.host, &self.record, session, head)
            .map_err(|(_, reason)| reason)?;
        self.clean_head(Some(head))?;
        if self.record["session_id"] != session {
            return Err("fix requested another writer session".into());
        }
        let stop = if native_writer::rounds::tracked(&self.record) {
            self.record["round_stop"].as_str()
        } else {
            native_writer::round_stop(&self.counts)
        };
        if let Some(reason) = stop {
            return Err(format!("round_stop: {reason}"));
        }
        let receipt = self.load_review(head, review, Verdict::RequestChanges)?;
        let text = receipt["text"].as_str().ok_or("missing review findings")?;
        let prompt = native_writer::fix_prompt(head, text);
        self.host.bind_writer_artifact_paths(&mut self.record);
        native_writer::begin_fix_round(&mut self.record, session, head);
        let (_, fixed) = self.turn(Some(session), &prompt)?;
        native_writer::complete_fix_round(&mut self.record, &fixed)?;
        self.host.save(&self.record)?;
        if fixed == head {
            return Err("fix left the batch head unchanged".into());
        }
        Ok(Fix { head: fixed })
    }

    /// Publish the accepted head and save the milestone only after the push step succeeds.
    fn push(&mut self, head: &str, stamp: &str, review: &str) -> Result<Push, String> {
        self.renew()?;
        self.stamp(head, Some(stamp))?;
        let accepted = self.load_review(head, review, Verdict::Accept)?;
        self.host.gates()?;
        self.host.end_cargo_target(false);
        let _guard = self.host.lock_worktree(super::lease_wait::Needs {
            policy: pg_worker_core::writer_publish::is_managed_repository(&self.host.repo),
            ..Default::default()
        })?;
        self.clean_head(Some(head))?;
        self.record["review"] = accepted;
        if !native_writer::record_head_acceptance(&mut self.record, head) {
            return Err("accepted head has no native review seat evidence".into());
        }
        self.host.save(&self.record)?;
        self.host.check_publication(head)?;
        let pushed = self.shell.push(head, stamp)?;
        stage::reached(&mut self.record, stage::Reached::Pushed, head);
        self.host.save(&self.record)?;
        Ok(pushed)
    }

    fn ci_class(&mut self, head: &str, pr: u64) -> Result<CiClass, String> {
        self.renew()?;
        let output = self.services.ci_class(head, pr)?;
        self.green = Some((
            head.into(),
            pr,
            CiClass {
                classification: output.classification,
                run: output.run,
                attempt: output.attempt,
            },
        ));
        Ok(output)
    }

    fn train_join(
        &mut self,
        head: &str,
        pr: u64,
        run: u64,
        attempt: u32,
    ) -> Result<TrainJoin, String> {
        self.renew()?;
        let Some((saved_head, saved_pr, ci)) = &self.green else {
            return Err("recorded CI evidence unavailable".into());
        };
        if (saved_head.as_str(), *saved_pr, ci.run, ci.attempt) != (head, pr, run, attempt) {
            return Err("train join differs from the recorded CI attempt".into());
        }
        self.services.train_join(head, pr, ci)
    }
}

#[cfg(test)]
#[path = "head_gate_batch_push_tests.rs"]
mod publication_tests;

#[cfg(test)]
#[path = "native_batch_steps_marker_tests.rs"]
mod marker_tests;

#[cfg(test)]
#[path = "native_batch_steps_lifecycle_tests.rs"]
mod lifecycle_tests;

#[cfg(test)]
#[path = "native_batch_steps_actions_tests.rs"]
pub(in crate::native_writer_host) mod tests;
