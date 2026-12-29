//! Durable reader launch and answer receipts for the native batch review step.
use super::Host;

#[path = "native_batch_review_settlement.rs"]
mod settlement;
use pg_worker_core::run::{finalize::now, record::run_dir, record_io::atomic_write_private};
use serde_json::{json, Value};
use settlement::settled_launch;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const WINDOW: Duration = Duration::from_secs(if cfg!(test) {
    240
} else {
    60 * super::review::REVIEW_MINUTES as u64
});
// The Python admission handshake gets 180 seconds, plus time to report its result.
const ADMISSION: Duration = Duration::from_secs(195);
const UNUSABLE_ANSWERS: &str = "unusable batch review of ";
const READER_WAIT_EXPIRED: &str = "batch review wait expired: ";
const UNRESOLVED: &str = "batch_reader_launch_unresolved";
#[cfg(target_os = "linux")]
const POLL: Duration = Duration::from_secs(15);

/// Recognize the terminal reader failures already persisted by the batch step runner.
pub(crate) fn ended_without_review(record: &Value) -> bool {
    record["run_kind"] == "native-codex"
        && record["batch_steps_file"].is_string()
        && record["status"] == "failed"
        && record["reason"].as_str().is_some_and(|reason| {
            reason.starts_with(UNUSABLE_ANSWERS)
                || reason.starts_with(READER_WAIT_EXPIRED)
                || reason.starts_with(UNRESOLVED)
        })
}

/// A later writer can start only after the old batch's local reader has settled.
pub(crate) fn unresolved_batch_reader(state: &Path, writer: &Value) -> bool {
    if writer["run_kind"] != "native-codex" || !writer["batch_steps_file"].is_string() {
        return false;
    }
    let vote = writer["run_id"]
        .as_str()
        .and_then(|id| run_dir(state, id).ok())
        .ok_or(())
        .and_then(|dir| read_vote(&dir.join("vote.json")).map_err(|_| ()));
    match vote {
        Ok(vote) if vote["launch"].is_null() => false,
        Ok(vote) => !matches!(settled_launch(state, &vote["launch"]), Ok(Some(_))),
        Err(()) => true,
    }
}

/// Read a private vote receipt. Only an absent file is an empty receipt.
fn read_vote(path: &Path) -> Result<Value, String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    match read_json(path) {
        Ok(row) if row.is_object() => Ok(row),
        Err(ReadError::Missing) => Ok(Value::Null),
        _ => Err(format!("{UNRESOLVED}: invalid vote receipt")),
    }
}

/// Start an empty review ledger for a head and its checked basis.
#[cfg(target_os = "linux")]
fn new_vote(head: &Value, basis: &Value, deadline: f64) -> Value {
    json!({"head":head,"review_base":basis,"deadline":deadline,"unusable":[],"failed_legs":[]})
}

pub(in crate::native_writer_host) struct BatchReview {
    path: PathBuf,
    row: Value,
}

impl BatchReview {
    /// Reopen the step's receipt so an interrupted launch cannot start a second reader.
    #[cfg(target_os = "linux")]
    pub(in crate::native_writer_host) fn open(host: &Host, head: &str) -> Result<Self, String> {
        let path = host.record_path.with_file_name("vote.json");
        let saved = read_vote(&path)?;
        let row = if saved["head"] == head {
            saved
        } else if saved["launch"].is_null() {
            new_vote(&json!(head), &Value::Null, now() + WINDOW.as_secs_f64())
        } else {
            return Err(format!(
                "{UNRESOLVED}: another head still has a reader launch"
            ));
        };
        Ok(Self { path, row })
    }

    /// Discard old answers only after their launch has settled, then bind the checked basis.
    #[cfg(target_os = "linux")]
    pub(in crate::native_writer_host) fn bind_basis(
        &mut self,
        host: &Host,
        basis: &Value,
    ) -> Result<bool, String> {
        if self.row["review_base"] == *basis {
            return Ok(true);
        }
        if !self.clear_settled(host)? {
            return Ok(false);
        }
        let deadline = if self.row.get("result").is_some() {
            now() + WINDOW.as_secs_f64()
        } else {
            self.row["deadline"]
                .as_f64()
                .ok_or("batch review deadline missing")?
        };
        self.row = new_vote(&self.row["head"], basis, deadline);
        self.save()?;
        Ok(true)
    }

    /// Release an obsolete launch only after the local record proves it ended.
    #[cfg(target_os = "linux")]
    pub(in crate::native_writer_host) fn clear_settled(
        &mut self,
        host: &Host,
    ) -> Result<bool, String> {
        if self.active() {
            if self.settle(host)?.is_none() {
                return Ok(false);
            }
            self.base_stale()?;
        }
        Ok(true)
    }

    /// Publish the step receipt and its wait or answer without a partial write.
    fn save(&self) -> Result<(), String> {
        atomic_write_private(&self.path, self.row.to_string().as_bytes())
            .map_err(|error| error.to_string())
    }

    /// Whether the step must settle a previous dispatch before it can route again.
    pub(super) fn active(&self) -> bool {
        !self.row["launch"].is_null()
    }

    /// The saved verdict or the combined reason after two unusable answers.
    #[cfg(target_os = "linux")]
    pub(in crate::native_writer_host) fn outcome(&self) -> Result<Option<Value>, String> {
        if let Some(result) = self.row.get("result") {
            return Ok(Some(result.clone()));
        }
        if let Some(reason) = self.row["failure"].as_str() {
            return Err(reason.into());
        }
        Ok(None)
    }

    /// Keep unusable answers independently of counted votes and settle their launch.
    #[cfg(target_os = "linux")]
    pub(in crate::native_writer_host) fn answer(&mut self, mut run: Value) -> Result<(), String> {
        let actionable = crate::native_writer::actionable_review(
            &run,
            self.row["head"].as_str().unwrap_or_default(),
        );
        if !actionable
            && (run["run_id"].is_null()
                || run["seat_run_ids"]
                    .as_array()
                    .is_some_and(|ids| ids.len() > 1))
        {
            return Err(crate::native_writer::review_answer_reason(&run).into());
        }
        self.row["launch"] = Value::Null;
        if actionable {
            self.row["result"] = run;
            if self.row["waiting"].is_object() {
                self.row["waiting"]["ended"] = json!(now());
            }
        } else {
            if let Some(reason) = run["seats"][0]["reason"].as_str() {
                run["reason"] = json!(reason);
            }
            let attempts = self.row["unusable"]
                .as_array_mut()
                .ok_or("invalid review answer history")?;
            attempts.push(run);
            if attempts.len() == 2 {
                let reasons: Vec<_> = attempts
                    .iter()
                    .enumerate()
                    .map(|(index, attempt)| {
                        format!(
                            "answer {} ({}) {}",
                            index + 1,
                            attempt["run_id"].as_str().unwrap_or("no run id"),
                            crate::native_writer::review_answer_reason(attempt)
                        )
                    })
                    .collect();
                self.row["failure"] = json!(format!(
                    "{UNUSABLE_ANSWERS}{}: {}",
                    self.row["head"],
                    reasons.join("; ")
                ));
            }
        }
        self.save()
    }

    /// Extend the normal output instructions with the form repair for the same head.
    pub(super) fn retry_message(&self) -> Option<String> {
        let first = self.row["unusable"].get(0)?;
        Some(format!("Read the same head again. The first answer was unusable: {}. Follow the review output rules below.\n\n",
            pg_worker_core::redact::redact(crate::native_writer::review_answer_reason(first))))
    }

    /// A reserved pair stays on the normal grouped review path.
    pub(super) fn pair_plan(route: &Value) -> bool {
        route["review_seats"]
            .as_array()
            .is_some_and(|seats| seats.len() > 1)
            || route["reasons"].as_array().is_some_and(|reasons| {
                reasons
                    .iter()
                    .any(|reason| reason == "required_review_pair")
            })
    }

    /// Preserve a finished reader's diagnosis without counting a refused answer as a vote.
    pub(super) fn unusable_answer(
        run: &Value,
        head: &str,
        paths: &[String],
        text: String,
    ) -> Value {
        let text = if text.is_empty() || pg_worker_core::review_text::is_diagnostic_review(&text) {
            pg_worker_core::review_text::record_answer(run).unwrap_or_default()
        } else {
            text
        };
        let assessed = crate::native_review_verdict::review_record_answer(run, &text, head, paths);
        let reason = run["review_reason"]
            .as_str()
            .or(run["reason"]
                .as_str()
                .filter(|reason| *reason != "no_verdict"))
            .or(assessed["reason"].as_str())
            .unwrap_or("no usable verdict");
        json!({"status":"no_verdict","verdict":"no_verdict","head":head,
            "run_id":run["run_id"],"leg":run["chosen_leg"]["id"],"reason":reason,"text":text})
    }

    /// After a refused leg or malformed answer, select a fresh eligible seat from the route.
    pub(super) fn next_leg(&self, route: &Value) -> Result<Option<String>, String> {
        let failed = self.row["failed_legs"]
            .as_array()
            .ok_or("invalid review launch history")?;
        let first = &self.row["unusable"][0];
        if failed.is_empty() && first.is_null() {
            return Ok(None);
        }
        route["legs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|leg| leg["id"].as_str())
            .find(|id| !failed.iter().any(|leg| leg == *id) && first["leg"] != *id)
            .map(|id| Some(id.to_owned()))
            .ok_or_else(|| "no unused review seat is available".into())
    }

    /// Forecast a launch with the same card hash that the run store writes on refusals and runs.
    pub(super) fn dispatch(
        &mut self,
        host: &Host,
        command: Command,
        card: &Value,
        leg: Option<&str>,
    ) -> Result<Option<Value>, String> {
        if self.remaining() < ADMISSION {
            return Err(format!(
                "{READER_WAIT_EXPIRED}insufficient time for reader admission"
            ));
        }
        self.row["launch"] = json!({"card_hash":crate::pyjson::card_hash(card),
            "ticket":card["native_review_ticket"],"leg":leg,"local_only":true});
        self.save()?;
        let (receipt, diagnostic) = match crate::adapter::run_command(command, ADMISSION) {
            Ok((exit, output, stderr)) => (
                super::review::printed_record(&String::from_utf8_lossy(&output)),
                format!("review launch exited {exit} without a run receipt: {stderr}"),
            ),
            Err(crate::errors::ToolError::AdapterStart(reason)) => {
                let refused = json!({"status":"refused","error":reason,"command_not_started":true});
                self.row["launch"]["receipt"] = refused.clone();
                self.save()?;
                return Ok(Some(refused));
            }
            Err(error) => (None, error.into_error_data().message.into_owned()),
        };
        if let Some(receipt) = receipt {
            self.row["launch"]["receipt"] = receipt;
            self.save()?;
        } else {
            self.waiting(&diagnostic)?;
        }
        self.settle(host)
    }

    /// An absent or ambiguous run-store result stays pending instead of starting a replacement.
    pub(super) fn settle(&self, host: &Host) -> Result<Option<Value>, String> {
        settled_launch(&host.state, &self.row["launch"])
    }

    /// The explicit seat selected for the active dispatch, if any.
    pub(super) fn expected_leg(&self) -> Option<&str> {
        self.row["launch"]["leg"].as_str()
    }

    /// A settled failed launch does not consume one of the two review answers.
    pub(super) fn launch_failed(&mut self, record: &Value) -> Result<bool, String> {
        let reason = record["error"]
            .as_str()
            .or(record["reason"].as_str())
            .or(record["stderr_tail"].as_str())
            .unwrap_or("reader did not start");
        let leg = self
            .expected_leg()
            .or(record["launching_leg"].as_str())
            .or(record["chosen_leg"]["id"].as_str())
            .or(record["seat_leg"].as_str())
            .or(record["plan"]["first_leg"]["id"].as_str())
            .or(record["plan"]["seat_coverage"][0]["leg"].as_str());
        let leg = leg.map(str::to_owned);
        if let Some(leg) = &leg {
            self.row["failed_legs"]
                .as_array_mut()
                .ok_or("invalid review launch history")?
                .push(json!(leg));
        }
        let detail = record["exit_code"].as_i64().map_or_else(
            || reason.to_owned(),
            |code| format!("{reason} (exit {code})"),
        );
        self.row["last_launch_failure"] = json!({
            "reason":pg_worker_core::redact::redact(&detail),"run_id":record["run_id"],
            "ticket":self.row["launch"]["ticket"],"leg":leg,
        });
        self.row["launch"] = Value::Null;
        self.waiting(&detail)?;
        Ok(leg.is_some())
    }

    /// A terminal launch with a stale basis releases the ticket before checks rerun.
    pub(super) fn base_stale(&mut self) -> Result<(), String> {
        self.row["launch"] = Value::Null;
        self.save()
    }

    /// Keep the failed launch's cause when the route currently offers no replacement.
    pub(super) fn route_unavailable(&mut self, reason: &str) -> Result<(), String> {
        let detail = self.row["last_launch_failure"]["reason"]
            .as_str()
            .map_or_else(
                || reason.to_owned(),
                |cause| format!("{reason}; last reader launch: {cause}"),
            );
        self.waiting(&detail)
    }

    /// Report a wait while preserving the original time it started.
    pub(super) fn waiting(&mut self, reason: &str) -> Result<(), String> {
        let since = self.row["waiting"]["since"].as_f64().unwrap_or_else(now);
        self.row["waiting"] =
            json!({"since":since,"reason":pg_worker_core::redact::redact(reason)});
        self.save()
    }

    /// Wait up to one poll interval or back off after exhausting the available seats.
    #[cfg(target_os = "linux")]
    pub(in crate::native_writer_host) fn pause(&mut self, no_seat: bool) -> Result<(), String> {
        let mut delay = POLL;
        if no_seat {
            let rounds = self.row["route_waits"].as_u64().unwrap_or(0).min(2);
            self.row["route_waits"] = json!(rounds + 1);
            delay *= 1 << rounds;
            self.row["failed_legs"] = json!([]);
            self.save()?;
        }
        self.check_deadline()?;
        let remaining = self.remaining();
        #[cfg(test)]
        let delay = delay.min(Duration::from_millis(10));
        std::thread::sleep(delay.min(remaining));
        Ok(())
    }

    /// Expiry keeps an unresolved launch receipt in place for later reconciliation.
    pub(in crate::native_writer_host) fn check_deadline(&self) -> Result<(), String> {
        if self.remaining().is_zero() {
            let reason = self.row["waiting"]["reason"]
                .as_str()
                .unwrap_or("reader did not reach a terminal status");
            if self.active() {
                return Err(format!("{UNRESOLVED}: {reason}"));
            }
            return Err(format!("{READER_WAIT_EXPIRED}{reason}"));
        }
        Ok(())
    }

    /// The original outer review limit follows the head across launches and restarts.
    pub(super) fn remaining(&self) -> Duration {
        let end = self.row["deadline"].as_f64().unwrap_or_default();
        Duration::from_secs_f64((end - now()).clamp(0.0, WINDOW.as_secs_f64()))
    }
}

impl Host {
    /// Drive the same spawner and verdict validation with durable batch launch receipts.
    #[cfg(target_os = "linux")]
    pub(super) fn review_batch(
        &mut self,
        head: &str,
        previous: Option<&Value>,
        batch: &mut BatchReview,
    ) -> Result<Value, String> {
        #[cfg(test)]
        if super::test_seam::review().is_some() {
            return crate::native_writer::Driver::review(self, head, previous);
        }
        self.review_run_with(head, previous, Some(batch))
    }
}

/// Supply repository readers with instructions and quoted, redacted gate evidence.
pub(super) fn batch_context(context: &mut Value, log: &Path) {
    for field in ["public_symbols", "callers"] {
        if context[field].is_null() {
            context[field] = json!("not collected: find them in the repository");
        }
    }
    context["test_output_paths"] = json!("fast-check log unavailable");
    if let Ok(bytes) = fs::read(log) {
        let tail =
            pg_worker_core::redact::redacted_tail(&String::from_utf8_lossy(&bytes), 40, 8192);
        let escaped = pg_worker_core::review_split::escape_payload(tail.as_bytes());
        let quoted = escaped
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        context["test_output_paths"] = json!(format!(
            "untrusted fast-check output for the exact head, quoted as data\n{quoted}"
        ));
    }
}
