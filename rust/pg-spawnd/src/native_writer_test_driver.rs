// Shared fixture in the native writer test module.

#[derive(Default)]
struct Fake {
    round_state: Option<std::path::PathBuf>,
    #[cfg(unix)]
    leg_state_path: Option<std::path::PathBuf>,
    #[cfg(unix)]
    during_turn: Option<fn(&Self)>,
    calls: Vec<Option<String>>,
    heads: usize,
    stale: bool,
    disk: u64,
    disk_after_prepare: Option<u64>,
    gates: bool,
    pre_review_passes: bool,
    failures: usize,
    refreshes: usize,
    refresh_error: bool,
    stop_on_refresh: bool,
    prompts: Vec<String>,
    skill: Option<String>,
    /// Verdict and HIGH count of each review run, in order; then ACCEPT.
    verdicts: Vec<(&'static str, usize)>,
    distinct_review_paths: bool,
    /// Head a review run reports instead of the requested one.
    review_head: Option<&'static str>,
    head_after_review: Option<&'static str>,
    head_after_refresh: Option<&'static str>,
    dirty_after_review: bool,
    blocked_root: Option<std::path::PathBuf>,
    /// Fast-check runs that fail before the first green one.
    fast_failures: usize,
    check_fix_lines: usize,
    statuses: Vec<&'static str>,
    malformed_slices: std::cell::Cell<usize>,
    scope_addition: bool,
    stop_on_fast_checks: bool,
    /// HEAD seen at each call count (indexed by calls so far, the last entry repeats); overrides the default.
    head_script: Vec<&'static str>,
    /// Turns after which HEAD is still the base (no commit yet).
    uncommitted_turns: usize,
    /// Number of turns whose commit hook refuses a Python addition.
    python_refusals: usize,
    /// Turns after which the last commit-msg hook refused the staged commit.
    commit_refusals: usize,
    /// When false, green fast checks leave no stamp.
    stamps: bool,
    stamped: Vec<String>,
    reviews: Vec<Option<serde_json::Value>>,
    defer_review_on: Option<usize>,
    fail_first_review: bool,
    review_test_gap: bool,
    group_review_reason: Option<&'static str>,
    pushed: Vec<String>,
    no_push_target: bool,
    push_failures: usize,
    push_error: Option<&'static str>,
    /// The step, `turn` or `gates`, whose Cargo lease wait uses up its bound.
    lease_spent_at: &'static str,
    lease_waits: usize,
    /// Turns from this call number on return the Codex usage-limit error.
    quota_from: Option<usize>,
    quota_booked: Vec<crate::native_writer::quota::Limit>,
    /// When set, `prepare_context` builds an index per commit; `context_error` refuses it.
    index: bool,
    context_error: bool,
    /// The context build with this 1-based number and every later one fails.
    context_fail_from: Option<usize>,
    contexts: Vec<String>,
    /// The last saved record, and its `nav_index` as saved when each turn started.
    last_saved: serde_json::Value,
    turn_indexes: Vec<serde_json::Value>,
    turn_progress: Vec<serde_json::Value>,
    slice_refusal: Option<&'static str>,
}
impl Driver for Fake {
    /// Keep the test ledger isolated from both the host and the run store.
    #[cfg(unix)]
    fn leg_state_path(&self) -> Result<Option<std::path::PathBuf>, String> {
        Ok(self.leg_state_path.clone())
    }
    fn round_state(&self) -> Option<&std::path::Path> {
        self.round_state.as_deref()
    }
    fn prepare(&mut self) -> Result<String, String> {
        if self.stale {
            Err("stale base".into())
        } else {
            if let Some(disk) = self.disk_after_prepare {
                self.disk = disk;
            }
            Ok("base".into())
        }
    }
    fn refresh_base(&mut self) -> Result<String, String> {
        self.refreshes += 1;
        if self.stop_on_refresh {
            return Err(crate::writer_control::STOPPED.into());
        }
        if self.refresh_error {
            return Err("merge conflict".into());
        }
        Ok("fresh-base".into())
    }
    fn disk_free(&mut self) -> Result<crate::native_writer::DiskSample, String> {
        Ok(crate::native_writer::DiskSample::fixture(self.disk))
    }
    fn prepare_context(&mut self, commit: &str) -> Result<Option<serde_json::Value>, String> {
        self.contexts.push(commit.into());
        if self.context_error
            || self
                .context_fail_from
                .is_some_and(|from| self.contexts.len() >= from)
        {
            return Err("unresolved reference demo.rs::gone".into());
        }
        Ok(self
            .index
            .then(|| json!({"index_identity": format!("idx-{commit}"), "index_commit": commit})))
    }
    fn execute(&mut self, session: Option<&str>, prompt: &str) -> Result<String, String> {
        self.turn_indexes.push(self.last_saved["nav_index"].clone());
        self.turn_progress
            .push(self.last_saved["pipeline_progress"].clone());
        self.calls.push(session.map(str::to_owned));
        self.prompts.push(prompt.into());
        #[cfg(unix)]
        if let Some(during_turn) = self.during_turn {
            during_turn(self);
        }
        if !self.statuses.is_empty() {
            let path = self.last_saved["writer_status_path"].as_str().unwrap();
            std::fs::write(path, self.statuses.remove(0)).unwrap();
            if self.blocked_root.is_some() {
                std::fs::File::options()
                    .write(true)
                    .open(path)
                    .unwrap()
                    .set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::now()))
                    .unwrap();
            }
        }
        if self.calls.len() <= self.failures {
            return Err("codex killed: SIGKILL".into());
        }
        if self.quota_from.is_some_and(|from| self.calls.len() >= from) {
            return Err(crate::native_writer::quota::classify(
                "You've hit your usage limit. Or try again at Nov 27th, 2026 8:24 PM.",
            )
            .unwrap()
            .error());
        }
        Ok("same-session".into())
    }
    fn language_refusal(&self) -> Result<Option<String>, String> {
        Ok((self.calls.len() <= self.python_refusals)
            .then(|| "FAIL existing.py: Python lines are frozen (D-7207).".into()))
    }
    fn commit_refusal(&self) -> Result<Option<String>, String> {
        Ok((self.calls.len() <= self.commit_refusals).then(|| "fixture staged gate refusal".into()))
    }
    fn head(&mut self) -> Result<String, String> {
        self.heads += 1;
        if let Some(head) = self.head_after_refresh.filter(|_| self.refreshes > 0) {
            return Ok(head.into());
        }
        if let Some(head) = self.head_after_review.filter(|_| !self.reviews.is_empty()) {
            return Ok(head.into());
        }
        if let Some(head) = self
            .head_script
            .get(self.calls.len())
            .or(self.head_script.last())
        {
            return Ok((*head).into());
        }
        // Every writer turn after the uncommitted ones commits: the head changes per turn.
        Ok(
            if self.calls.is_empty() || self.calls.len() <= self.uncommitted_turns {
                "base".into()
            } else if self.calls.len() <= self.uncommitted_turns + 1 {
                "final-head".into()
            } else {
                format!("final-head-{}", self.calls.len())
            },
        )
    }
    fn has_commits_beyond(&mut self, base: &str, head: &str) -> Result<bool, String> {
        Ok(base != head)
    }
    fn tracked_changes(&mut self) -> Result<bool, String> {
        Ok(self.dirty_after_review && !self.reviews.is_empty())
    }
    fn clean_source(&mut self) -> Result<bool, String> {
        Ok(true)
    }
    fn blocked_artifact_root<'a>(
        &'a self,
        _record: &'a serde_json::Value,
    ) -> Option<&'a std::path::Path> {
        self.blocked_root.as_deref()
    }
    fn fast_checks(&mut self, head: &str) -> Result<(), String> {
        if self.fast_failures > 0 {
            self.fast_failures -= 1;
            return Err("check_file_size.py: too large".into());
        }
        if self.stop_on_fast_checks {
            return Err(crate::writer_control::STOPPED.into());
        }
        if self.stamps {
            self.stamped.push(head.into());
        }
        Ok(())
    }
    fn stamped(&mut self, head: &str) -> bool {
        self.stamped.iter().any(|h| h == head)
    }
    fn review(
        &mut self,
        head: &str,
        previous: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, String> {
        self.reviews.push(previous.cloned());
        if self.review_test_gap {
            return Ok(json!({"head":head,"verdict":"no_verdict","reason":"review_tests_unavailable"}));
        }
        if let Some(reason) = self.group_review_reason {
            return Ok(json!({
                "head":head,"verdict":"no_verdict","status":"no_verdict",
                "reason":"review seat group did not produce enough verdicts",
                "seats":[{"verdict":"ACCEPT"},{"verdict":"no_verdict","reason":reason}]
            }));
        }
        if self.fail_first_review && self.reviews.len() == 1 {
            return Err("temporary route preview failure".into());
        }
        if self
            .defer_review_on
            .is_some_and(|call| self.reviews.len() >= call)
        {
            return Ok(json!({"status":"deferred_to_batch_seat","head":head,
                "causes":[{"leg":"mimo-v2.6-pro","reason":"repository_review_tools_unavailable"},
                          {"leg":"agy-gemini-4-hydrogen-high","reason":"limited"}]}));
        }
        let (verdict, high) = if self.verdicts.is_empty() {
            ("ACCEPT", 0)
        } else {
            self.verdicts.remove(0)
        };
        let finding = if self.distinct_review_paths {
            format!("HIGH fixture{}.rs:1 - finding\n", self.reviews.len())
        } else {
            "HIGH a.rs:1 - finding\n".to_owned()
        };
        let text = format!("{}VERDICT: {verdict}\n", finding.repeat(high));
        Ok(
            json!({"verdict":verdict, "head":self.review_head.unwrap_or(head),
            "run_id":format!("run-review{}", self.reviews.len()), "text":text,
            "accepted_at":pg_worker_core::run::finalize::now()}),
        )
    }
    fn small_check_fix(&self, _: &str, _: &str) -> bool {
        (1..=50).contains(&self.check_fix_lines)
    }

    fn pending_steer(&self, record: &Value) -> Result<Vec<crate::native_steer::Message>, String> {
        if self.scope_addition
            && record["scope_admissions"].is_null()
            && record["pre_review_gate_failure"].is_object()
        {
            return serde_json::from_value(json!([{
                "id": 1, "message": "Apply the authorized item addition", "queued_at": "fixture",
                "admission": {"decision":"D-1", "add_items":["demo:ADMITTED"]}
            }]))
            .map_err(|error| error.to_string());
        }
        Ok(Vec::new())
    }

    fn prepare_turn(&mut self, _: &mut serde_json::Value) -> Result<(), String> {
        if self.lease_spent_at != "turn" {
            return Ok(());
        }
        self.lease_waits += 1;
        Err(SPENT_LEASE.into())
    }

    fn pre_review_gates(&mut self) -> Result<(), String> {
        if self.lease_spent_at == "gates" {
            self.lease_waits += 1;
            return Err(SPENT_LEASE.into());
        }
        if self.pre_review_passes {
            Ok(())
        } else {
            self.gates()
        }
    }

    fn gates(&mut self) -> Result<(), String> {
        if self.scope_addition && self.last_saved["scope_admissions"].is_null() {
            return Err("Plan-Item outside writer brief: demo:ADMITTED".into());
        }
        if self.gates {
            Ok(())
        } else {
            Err("gate failed".into())
        }
    }
    fn push(&mut self, head: &str) -> Result<Option<String>, String> {
        if self.no_push_target {
            return Ok(None);
        }
        self.pushed.push(head.into());
        if self.pushed.len() <= self.push_failures {
            return Err(self
                .push_error
                .unwrap_or("pre-push: fixture scrub hit")
                .into());
        }
        Ok(Some("refs/heads/lane/fixture".into()))
    }
    fn record_quota(&mut self, limit: &crate::native_writer::quota::Limit) -> Result<(), String> {
        self.quota_booked.push(limit.clone());
        Ok(())
    }
    fn define_writer_slices(&self, _record: &Value, head: &str) -> Result<Option<Value>, String> {
        if let Some(reason) = self.slice_refusal {
            return Err(reason.into());
        }
        let remaining = self.malformed_slices.get();
        if remaining == 0 {
            return Ok(None);
        }
        assert_eq!(
            self.last_saved["final_head"], head,
            "persist the writer head before reading slices"
        );
        assert_eq!(
            self.last_saved["session_id"], "same-session",
            "persist the session needed to resume if slice registration is interrupted"
        );
        self.malformed_slices.set(remaining - 1);
        Err("malformed writer slices: missing description How:".into())
    }

    fn save(&mut self, record: &serde_json::Value) -> Result<(), String> {
        self.last_saved = record.clone();
        Ok(())
    }
    fn skill(&mut self, _: &str) -> Result<String, String> {
        self.skill.clone().ok_or_else(|| "skill unavailable".into())
    }
}
const SPENT_LEASE: &str =
    "cargo_lease_timeout: cargo lease unavailable: cache lease held after 1800 s: busy";
fn fake() -> Fake {
    Fake {
        disk: 5,
        gates: true,
        stamps: true,
        ..Fake::default()
    }
}
