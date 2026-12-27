//! Publish the saved writer head and its checks in the writer's run chain.
use super::{native_writer, Actions, Driver, Fix};
use pg_worker_core::run::chain_record::{self, Admission, Common, Receipt, Write};
use serde_json::{json, Value};

impl Actions {
    /// Save the step input and the committed turn together before publishing its receipt.
    pub(super) fn turn(
        &mut self,
        step: &str,
        from: &str,
        session: Option<&str>,
        prompt: &str,
    ) -> Result<(String, String), String> {
        let actual = native_writer::batch_turn(&mut self.host, &mut self.record, session, prompt)
            .map_err(|(_, reason)| reason)?;
        if actual.is_empty() || session.is_some_and(|expected| actual != expected) {
            return Err("native turn returned another writer session".into());
        }
        self.host.save_writer_changes(&self.items)?;
        let head = self.clean_head(None)?;
        if !self.host.has_commits_beyond(&self.services.base, &head)? {
            return Err(
                "native turn failed to return the bound session and a committed head".into(),
            );
        }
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
        if previous.as_ref().is_some_and(|row| {
            row.common.state == status
                && row.common.reason.as_deref() == reason
                && row.detail == detail
        }) {
            return Ok(());
        }
        let mut common = if let Some(row) = previous {
            row.common
        } else if let Some(mut row) = chain_record::read_bound::<Admission>(state, run, None)
            .map_err(|error| error.to_string())?
        {
            if row.common.state != "admitted" {
                return Err("chain admission is not admitted".into());
            }
            row.common.attempt = 0;
            row.common
        } else {
            Common {
                schema: chain_record::SCHEMA,
                batch_id: self.record["pick_id"].as_str().unwrap_or(run).into(),
                writer_run_id: run.clone(),
                repository: self.services.repo.clone(),
                items: self.services.receipt_items()?,
                time: chrono::Utc::now(),
                attempt: 0,
                state: String::new(),
                reason: None,
            }
        };
        if common.repository != self.services.repo
            || !common.items.iter().map(|item| &item.key).eq(&self.items)
        {
            return Err("write receipt differs from the admitted repository or roster".into());
        }
        common.attempt = common
            .attempt
            .checked_add(1)
            .ok_or("write receipt attempt overflow")?;
        common.time = chrono::Utc::now();
        common.state = status.into();
        common.reason = reason.map(str::to_owned);
        chain_record::write(state, &Receipt { common, detail }).map_err(|error| error.to_string())
    }
}
