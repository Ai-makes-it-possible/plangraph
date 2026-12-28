//! Bind Keeper's split-review dispatcher and publish the joined integration witness.
use crate::errors::ToolError;
use pg_worker_core::{
    host_command,
    review_split::RUN_BOUND_REVIEW_HOLDER,
    run::{record::run_dir, record_io::atomic_write_private},
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    time::Duration,
};

pub(crate) const DISPATCHER_TOKEN_FILE: &str = "PG_PART_REVIEW_DISPATCHER_TOKEN_FILE";

#[derive(Default)]
pub(crate) struct Dispatcher {
    token_file: Option<PathBuf>,
}

impl Dispatcher {
    /// Pin the optional dispatcher file for both outbox calls before any seats start.
    pub(crate) fn configured() -> Result<Self, String> {
        let dispatcher = Self {
            token_file: std::env::var_os(DISPATCHER_TOKEN_FILE).map(PathBuf::from),
        };
        dispatcher.check_file()?;
        Ok(dispatcher)
    }

    /// Require a readable private credential without including its path or contents in errors.
    fn check_file(&self) -> Result<(), String> {
        if self
            .token_file
            .as_deref()
            .is_some_and(|path| crate::gateway_witness::open_private_credential(path).is_none())
        {
            return Err(format!(
                "{DISPATCHER_TOKEN_FILE} must name a readable private token file"
            ));
        }
        Ok(())
    }

    /// Set the file for the outbox child only; leases retain the supervisor's own login.
    pub(crate) fn invoke(&self, args: &[&str]) -> Result<Output, String> {
        self.check_file()?;
        let mut command = Command::new("plangraph");
        command.arg("keeper-outbox").args(args);
        if let Some(path) = &self.token_file {
            command.env("PG_TOKEN_FILE", path);
        }
        host_command::capture_with_environment(&mut command, Duration::from_secs(60))
            .map_err(|_| "Keeper part outbox unavailable".into())
    }

    /// Only the exact run-bound holder refusal is fatal before seats start.
    pub(crate) fn holder_refusal(&self, output: &Output) -> Option<String> {
        if output.status.success()
            || !String::from_utf8_lossy(&output.stderr)
                .lines()
                .any(|line| line.strip_prefix("keeper outbox: ") == Some(RUN_BOUND_REVIEW_HOLDER))
        {
            return None;
        }
        let instruction = if self.token_file.is_some() {
            "selects the holder. Point it at an independent dispatcher's token file."
        } else {
            "is unset. Set it to an independent dispatcher's token file."
        };
        Some(format!(
            "Use a separate dispatcher login to deliver split reviews of this item. {DISPATCHER_TOKEN_FILE} {instruction}"
        ))
    }
}

/// Release only the integration anchor, preserving its original review verdict and witness.
pub(crate) fn publish_anchor(state: &Path, group: &Value) -> Result<(), ToolError> {
    let fail = |message: &str| ToolError::Internal(message.into());
    let anchor = group["receipt_run_id"]
        .as_str()
        .ok_or_else(|| fail("joined approval has no integration anchor"))?;
    let run_ids: Vec<_> = group["seats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|seat| seat["run_id"].as_str())
        .collect();
    let mut record = crate::records::read_record(state, &json!(anchor))?;
    if record["review_group"]["name"] != "integration"
        || record["review_group"]["manifest_digest"] != group["manifest_digest"]
        || record["head_sha"] != group["manifest"]["head"]
        || record["run_id"] != anchor
    {
        return Err(fail(
            "integration anchor does not match the proven review manifest",
        ));
    }
    let fields = record
        .as_object_mut()
        .ok_or_else(|| fail("invalid integration seat record"))?;
    fields.remove("spawn_pin");
    fields.insert(
        "review_join".into(),
        json!({
            "head":group["manifest"]["head"],"manifest_digest":group["manifest_digest"],
            "seat_run_ids":run_ids,
        }),
    );
    let path = run_dir(state, anchor)
        .map_err(|_| fail("invalid integration anchor run"))?
        .join("record.json");
    atomic_write_private(&path, record.to_string().as_bytes())
        .map_err(|_| fail("could not publish integration witness"))
}
