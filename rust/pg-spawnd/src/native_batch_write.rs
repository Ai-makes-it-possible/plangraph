//! Publish the saved writer head and its checks in the writer's run chain.
use super::Actions;
use pg_worker_core::run::chain_record::{self, Admission, Common, Receipt, Write};
use serde_json::{json, Value};

impl Actions {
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
