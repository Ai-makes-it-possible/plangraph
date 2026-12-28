//! Durable reader launch and answer receipts for the native batch review step.
use super::{review_group, Host};
use pg_worker_core::run::{
    finalize::now,
    record::{is_terminal_status, valid_run_id},
    record_io::atomic_write_private,
};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command, time::Duration};

const WINDOW: Duration = Duration::from_secs(if cfg!(test) {
    15
} else {
    60 * super::review::REVIEW_MINUTES as u64
});
const UNUSABLE_ANSWERS: &str = "unusable batch review of ";
const READER_WAIT_EXPIRED: &str = "batch review wait expired: ";
#[cfg(target_os = "linux")]
const POLL: Duration = Duration::from_secs(15);

/// Recognize the terminal reader failures already persisted by the batch step runner.
pub(crate) fn ended_without_review(record: &Value) -> bool {
    record["run_kind"] == "native-codex"
        && record["batch_steps_file"].is_string()
        && record["status"] == "failed"
        && record["reason"].as_str().is_some_and(|reason| {
            reason.starts_with(UNUSABLE_ANSWERS) || reason.starts_with(READER_WAIT_EXPIRED)
        })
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
        let saved: Value = match fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data).map_err(|error| error.to_string())?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Null,
            Err(error) => return Err(error.to_string()),
        };
        let row = if saved["head"] == head {
            saved
        } else if saved["launch"].is_null() {
            json!({"head":head,"deadline":now() + WINDOW.as_secs_f64(),"unusable":[],"failed_legs":[]})
        } else {
            return Err("another head still has an unsettled reader launch".into());
        };
        Ok(Self { path, row })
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

    /// Keep all invalid answers independently of counted votes and settle their launch.
    #[cfg(target_os = "linux")]
    pub(in crate::native_writer_host) fn answer(&mut self, mut run: Value) -> Result<(), String> {
        self.row["launch"] = Value::Null;
        if crate::native_writer::actionable_review(
            &run,
            self.row["head"].as_str().unwrap_or_default(),
        ) {
            self.row["result"] = run;
            if self.row["waiting"].is_object() {
                self.row["waiting"]["ended"] = json!(now());
            }
        } else {
            let reasons: Vec<_> = run["seats"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|seat| {
                    seat["reason"].as_str().map(|reason| {
                        format!("{}: {reason}", seat["run_id"].as_str().unwrap_or("reader"))
                    })
                })
                .collect();
            if !reasons.is_empty() {
                run["reason"] = json!(reasons.join("; "));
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

    /// Decide if the previous outcome requires selecting a different eligible seat.
    pub(super) fn needs_route(&self) -> bool {
        self.row["failed_legs"]
            .as_array()
            .is_some_and(|legs| !legs.is_empty())
            || self.row["unusable"].get(0).is_some()
    }

    /// After a refused leg or malformed answer, select a fresh eligible seat from the route.
    pub(super) fn next_leg(&self, route: &Value) -> Result<Option<String>, String> {
        if !self.needs_route() {
            return Ok(None);
        }
        // A counted fallback group needs the spawner's full group coverage.
        if self.row["unusable"][0]["seats"]
            .as_array()
            .is_some_and(|seats| seats.len() > 1)
        {
            return Ok(None);
        }
        let failed = self.row["failed_legs"]
            .as_array()
            .ok_or("invalid review launch history")?;
        route["legs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|leg| leg["id"].as_str())
            .find(|id| {
                !failed.iter().any(|leg| leg == *id) && self.row["unusable"][0]["leg"] != *id
            })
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
        self.check_deadline()?;
        self.row["launch"] = json!({"card_hash":crate::pyjson::card_hash(card),
            "ticket":card["native_review_ticket"],"leg":leg});
        self.save()?;
        let (receipt, diagnostic) = match crate::adapter::run_command(
            command,
            self.remaining().min(Duration::from_secs(45)),
        ) {
            Ok((exit, output, stderr)) => (
                super::review::printed_record(&String::from_utf8_lossy(&output)),
                format!("review launch exited {exit} without a run receipt: {stderr}"),
            ),
            Err(crate::errors::ToolError::AdapterStart(reason)) => {
                return Ok(Some(json!({"status":"failed","error":reason})));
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
    pub(super) fn settle(&mut self, host: &Host) -> Result<Option<Value>, String> {
        let launch = &self.row["launch"];
        let Some(hash) = launch["card_hash"].as_str() else {
            return Err("invalid batch review launch identity".into());
        };
        let head = self.row["head"]
            .as_str()
            .ok_or("batch review head missing")?;
        let saved = &launch["receipt"];
        if saved["seat_group"].is_string() {
            if group_settled(saved) {
                return Ok(Some(saved.clone()));
            }
            return Ok(
                review_group::reload(&host.state, saved, head, host.python_src.as_deref())
                    .ok()
                    .filter(group_settled),
            );
        }
        if let Some(id) = saved["run_id"].as_str().filter(|id| valid_run_id(id)) {
            if settled_run(host, saved) {
                return Ok(Some(saved.clone()));
            }
            return Ok(crate::records::read_record(&host.state, &json!(id))
                .ok()
                .filter(|row| row["run_id"] == id && settled_run(host, row)));
        }
        if let Some(id) = launch["group"].as_str() {
            return Ok(review_group::recover_group(
                &host.state,
                id,
                head,
                host.python_src.as_deref(),
            )
            .ok()
            .filter(group_settled));
        }
        let record = match find_launch(host, hash) {
            Ok(Some(record)) => record,
            Ok(None) => return Ok(None),
            Err(error) => {
                self.waiting(&format!("could not reconcile reader launch: {error}"))?;
                return Ok(None);
            }
        };
        if let Some(id) = group_hint(&record) {
            // The first persisted member alone cannot establish that the other slots are clear.
            self.row["launch"]["group"] = json!(id);
            self.save()?;
            return self.settle(host);
        }
        self.row["launch"]["receipt"] = json!({"run_id":record["run_id"]});
        self.save()?;
        Ok(settled_run(host, &record).then_some(record))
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

/// A terminal row with a confirmed finish releases its seat. Older receipts omit the finish field.
fn settled(row: &Value) -> bool {
    row["status"].as_str().is_some_and(is_terminal_status)
        && row.get("ended").is_none_or(Value::is_number)
        && row["reason"] != "kill_incomplete"
        && row["survivors"].as_array().is_none_or(Vec::is_empty)
}

/// An automatically attached fallback can still own readers after its primary has ended.
fn settled_run(host: &Host, row: &Value) -> bool {
    settled(row)
        && review_group::attached(&host.state, row)
            .is_ok_and(|group| group.as_ref().is_none_or(group_settled))
}

/// Hold a group until every seat has released its process.
fn group_settled(row: &Value) -> bool {
    !review_group::live(row)
        && review_group::seats(row).is_ok_and(|seats| seats.iter().all(settled))
}

/// Search only by the ticket's unique card identity, including pre-checkout refusal rows.
fn find_launch(host: &Host, hash: &str) -> Result<Option<Value>, String> {
    let entries = match fs::read_dir(host.state.join("runs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut matches = entries.filter_map(Result::ok).filter_map(|entry| {
        let id = entry.file_name().into_string().ok()?;
        if !valid_run_id(&id) {
            return None;
        }
        let row = crate::records::read_record_file(&entry.path().join("record.json")).ok()?;
        (row["run_id"] == id && row["role"] == "review" && row["card_hash"] == hash).then_some(row)
    });
    let Some(first) = matches.next() else {
        return Ok(None);
    };
    let group = group_hint(&first);
    Ok(matches
        .all(|row| group.is_some() && group == group_hint(&row))
        .then_some(first))
}

/// Both normal seats and pre-launch refusals can carry a group reservation.
fn group_hint(row: &Value) -> Option<&str> {
    row["seat_group"]
        .as_str()
        .or(row["plan"]["seat_coverage"][0]["seat_group"].as_str())
}
