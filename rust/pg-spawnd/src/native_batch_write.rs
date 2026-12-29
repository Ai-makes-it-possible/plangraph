//! Publish the saved writer head and its checks in the writer's run chain.
use super::{native_writer, Actions, Driver, Fix};
use pg_worker_core::run::chain_record::{self, Admission, Receipt, Write};
use serde_json::{json, Value};

impl Actions {
    pub(super) fn interrupted_turn(&self, step: &str, from: &str) -> bool {
        self.record["batch_turn_intent"]["step"] == step
            && self.record["batch_turn_intent"]["from"] == from
    }

    /// Save the step input and the committed turn together before publishing its receipt.
    pub(super) fn turn(
        &mut self,
        step: &str,
        from: &str,
        session: Option<&str>,
        prompt: &str,
    ) -> Result<(String, String), String> {
        if let Some(failure) = self.record["gitconfig_gate_failure"].as_str() {
            return Err(failure.into());
        }
        let recovering = self.interrupted_turn(step, from);
        let expected_session = session;
        let intent = &self.record["batch_turn_intent"];
        let follow_up = recovering
            .then(|| intent["follow_up"].as_str())
            .flatten()
            .map(str::to_owned);
        let (session, completed) = if recovering {
            if let Some(actual) = intent["completed_session"].as_str() {
                (Some(actual.to_owned()), true)
            } else {
                let (actual, harness_completed) =
                    super::super::session::recover_turn(&self.host, intent, session)?;
                let same_launch =
                    follow_up.is_none() || intent["follow_up_turn"] == intent["writer_turn"];
                if harness_completed && same_launch {
                    let passed = intent["writer_turn"]
                        .as_u64()
                        .and_then(|index| self.record["writer_turns"].get(index as usize))
                        .is_some_and(|turn| turn["guard_passed"] == true);
                    if !passed || self.host.language_refusal()?.is_some() {
                        return Err("interrupted writer turn has no saved gate outcome".into());
                    }
                    (actual, true)
                } else {
                    (actual, false)
                }
            }
        } else {
            (session.map(str::to_owned), false)
        };
        let actual = if completed {
            session
                .clone()
                .expect("completed turn reported its session")
        } else {
            if recovering {
                if session.is_none() {
                    self.clean_head(Some(from))?;
                }
                let head = self.host.head()?;
                if head != self.services.base
                    && pg_worker_core::review_split::needs_review_parts(
                        &self.host.cwd,
                        &self.services.base,
                        &head,
                    )?
                {
                    return Err(pg_spawnd::step_runner::BATCH_REVIEW_TOO_LARGE.into());
                }
            }
            let offset = super::super::session::turn_log_offset(&self.host)?;
            self.record["batch_turn_intent"] = json!({"step":step,"from":from,"session":session,"log_offset":offset,"launch_marker":true});
            if let Some(follow_up) = &follow_up {
                self.record["batch_turn_intent"]["follow_up"] = json!(follow_up);
                self.record["batch_turn_intent"]["follow_up_turn"] =
                    json!(self.record["writer_turns"].as_array().map_or(0, Vec::len));
            }
            self.host.save(&self.record)?;
            match native_writer::batch_turn(
                &mut self.host,
                &mut self.record,
                session.as_deref(),
                follow_up.as_deref().unwrap_or(prompt),
            ) {
                Ok(actual) => actual,
                Err((_, reason)) => {
                    if !recovering && self.record["gitconfig_gate_failure"].is_null() {
                        self.record["batch_turn_intent"] = Value::Null;
                        self.host.save(&self.record)?;
                    }
                    return Err(reason);
                }
            }
        };
        if actual.is_empty()
            || expected_session.is_some_and(|expected| actual != expected)
            || session.as_ref().is_some_and(|expected| actual != *expected)
        {
            return Err("native turn returned another writer session".into());
        }
        self.host.save_writer_changes(&self.items)?;
        let head = self.clean_head(None)?;
        if !self.host.has_commits_beyond(&self.services.base, &head)? {
            return Err(
                "native turn failed to return the bound session and a committed head".into(),
            );
        }
        self.record["batch_turn_intent"] = Value::Null;
        self.record["session_id"] = json!(actual);
        self.record["final_head"] = json!(head);
        if head != from {
            self.record["batch_saved_turn"] = json!({
                "step":step, "from":from, "head":head, "session":actual
            });
        }
        self.host.save(&self.record)?;
        Ok((actual, head))
    }

    /// Reuse the exact saved turn only while its session and checkout still match.
    pub(super) fn saved_turn(
        &mut self,
        step: &str,
        from: &str,
        expected_session: Option<&str>,
    ) -> Result<Option<(String, String)>, String> {
        if let Some(failure) = self.record["gitconfig_gate_failure"].as_str() {
            return Err(failure.into());
        }
        let turn = &self.record["batch_saved_turn"];
        if turn["step"] != step || turn["from"] != from {
            return Ok(None);
        }
        let (Some(session), Some(head)) = (turn["session"].as_str(), turn["head"].as_str()) else {
            return Err("saved batch turn is missing the head or session".into());
        };
        if session.is_empty()
            || self.record["session_id"] != session
            || self.record["final_head"] != head
            || expected_session.is_some_and(|expected| session != expected)
        {
            return Err("saved batch turn differs from the run head or session".into());
        }
        let (session, head) = (session.to_owned(), head.to_owned());
        self.clean_head(Some(&head))?;
        Ok(Some((session, head)))
    }

    /// Complete the class checks and publish the fixed head on the first try or a retry.
    pub(super) fn publish_fix(&mut self, from: &str, head: String) -> Result<Fix, String> {
        native_writer::complete_fix_round(&mut self.record, &head)?;
        self.host.save(&self.record)?;
        if head == from {
            return Err("fix left the batch head unchanged".into());
        }
        self.save_written_head(&head, "fix")?;
        Ok(Fix { head })
    }

    /// Bind a completed writer turn to the admitted head before checks can start.
    pub(super) fn save_written_head(&self, head: &str, step: &str) -> Result<(), String> {
        self.publish_write("saved", None, Write {
            head: head.into(),
            basis: json!({"head":head,"base":self.services.base,"diff_base":self.services.base}),
            gates: Vec::new(),
            check_stamp: String::new(),
            saved_step: step.into(),
        })
    }

    /// Publish the exact checked basis and the gate results recorded in its green stamp.
    pub(super) fn save_checked_head(
        &self,
        head: &str,
        basis: Value,
        stamp: &str,
    ) -> Result<(), String> {
        let text = std::fs::read_to_string(stamp).map_err(|error| error.to_string())?;
        let mut gates = vec![json!({"gate":"fast_checks","status":"passed"})];
        gates.extend(
            text.lines()
                .filter(|line| line.starts_with("check "))
                .map(|line| json!(line)),
        );
        self.publish_write(
            "checked",
            None,
            Write {
                head: head.into(),
                basis,
                gates,
                check_stamp: stamp.into(),
                saved_step: "fast_checks".into(),
            },
        )
    }

    /// Record a failed check without issuing a green stamp for the head.
    pub(super) fn save_failed_checks(&self, head: &str, basis: Value) -> Result<(), String> {
        self.publish_write(
            "check_failed",
            Some("native fast checks did not pass"),
            Write {
                head: head.into(),
                basis,
                gates: vec![json!({"gate":"fast_checks","status":"failed"})],
                check_stamp: String::new(),
                saved_step: "fast_checks".into(),
            },
        )
    }

    /// Publish a new attempt only when the saved head, basis or gate results change.
    fn publish_write(
        &self,
        status: &str,
        reason: Option<&str>,
        detail: Write,
    ) -> Result<(), String> {
        let state = &self.host.state;
        let run = &self.host.run_id;
        let previous = chain_record::read_bound::<Write>(state, run, None)
            .map_err(|error| error.to_string())?;
        let admission = self.admitted_common(previous.as_ref().map(|row| &row.common))?;
        if previous.as_ref().is_some_and(|row| {
            row.common.batch_id != admission.batch_id
                || row.common.repository != admission.repository
                || row.common.items != admission.items
        }) {
            return Err(
                "write receipt differs from the admitted batch, repository or roster".into(),
            );
        }
        if previous.as_ref().is_some_and(|row| {
            row.common.state == status
                && row.common.reason.as_deref() == reason
                && row.detail == detail
        }) {
            return Ok(());
        }
        let mut common = admission;
        common.attempt = previous.map_or(0, |row| row.common.attempt);
        common.attempt = common
            .attempt
            .checked_add(1)
            .ok_or("write receipt attempt overflow")?;
        common.time = chrono::Utc::now();
        common.state = status.into();
        common.reason = reason.map(str::to_owned);
        chain_record::write(state, &Receipt { common, detail }).map_err(|error| error.to_string())
    }

    /// Get the roster for a new receipt from the launcher or the old bound claim.
    pub(super) fn admitted_common(
        &self,
        saved_write: Option<&chain_record::Common>,
    ) -> Result<chain_record::Common, String> {
        let admission =
            chain_record::read_bound::<Admission>(&self.host.state, &self.host.run_id, None)
                .map_err(|error| error.to_string())?;
        let common = match admission {
            Some(row) if row.common.state == "admitted" => row.common,
            Some(_) => return Err("launcher admission no longer holds the roster".into()),
            None if self.services.uses_launcher_admission() => {
                return Err("launcher admission missing".into())
            }
            None => match saved_write {
                Some(common) if common.batch_id == self.host.run_id => common.clone(),
                Some(_) => return Err("saved write receipt names another standalone batch".into()),
                None => self.standalone_common()?,
            },
        };
        if common.repository != self.services.repo
            || !common.items.iter().map(|item| &item.key).eq(&self.items)
        {
            return Err("launcher admission differs from the active repository or roster".into());
        }
        Ok(common)
    }

    /// Seed the first chain receipt for a saved standalone batch from its live Keeper epochs.
    fn standalone_common(&self) -> Result<chain_record::Common, String> {
        let claim = self.claim.as_ref().ok_or("saved batch claim unavailable")?;
        let grants = self.services.standalone_grants(&self.items, claim)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let claimant = self.services.principal(Some(deadline))?;
        let revisions =
            super::Services::admission_revisions(&self.items, &claimant, &grants, deadline)?;
        Ok(chain_record::Common {
            schema: chain_record::SCHEMA,
            batch_id: self.host.run_id.clone(),
            writer_run_id: self.host.run_id.clone(),
            repository: self.services.repo.clone(),
            items: self
                .items
                .iter()
                .cloned()
                .zip(revisions)
                .map(|(key, revision)| chain_record::Item { key, revision })
                .collect(),
            time: chrono::Utc::now(),
            attempt: 1,
            state: "admitted".into(),
            reason: None,
        })
    }
}
