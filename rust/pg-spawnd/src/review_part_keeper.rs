//! Bind Keeper's split-review dispatcher and publish the joined integration witness.
use crate::errors::ToolError;
use pg_worker_core::{
    host_command,
    review_split::{DISPATCHER_CREDENTIAL_ERROR, DISPATCHER_FILE_ID_ENV, RUN_BOUND_REVIEW_HOLDER},
    run::{
        private_credential::PrivateCredential, record::run_dir, record_io::atomic_write_private,
    },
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
    token_file: Option<Box<(PathBuf, PrivateCredential)>>,
    explicit_file: bool,
}

impl Dispatcher {
    /// Hold the selected file open so its identity cannot be reused between outbox calls.
    pub(crate) fn configured() -> Result<Self, String> {
        let explicit = std::env::var_os(DISPATCHER_TOKEN_FILE);
        let explicit_file = explicit.is_some();
        let Some(path) = explicit.or_else(|| std::env::var_os("PG_TOKEN_FILE")) else {
            return Ok(Self::default());
        };
        let path = PathBuf::from(path);
        let credential = PrivateCredential::open(&path).ok_or_else(credential_refusal)?;
        Ok(Self {
            token_file: Some(Box::new((path, credential))),
            explicit_file,
        })
    }

    /// Set the file for the outbox child only; leases retain the supervisor's own login.
    pub(crate) fn invoke(&self, args: &[&str]) -> Result<Output, String> {
        let mut command = Command::new("plangraph");
        command
            .arg("keeper-outbox")
            .args(args)
            .env_remove(DISPATCHER_FILE_ID_ENV);
        if let Some((path, credential)) = self.token_file.as_deref() {
            command
                .env("PG_TOKEN_FILE", path)
                .env(DISPATCHER_FILE_ID_ENV, credential.identity());
        }
        host_command::capture_with_environment(&mut command, Duration::from_secs(60))
            .map_err(|_| "Keeper part outbox unavailable".into())
    }

    /// Recognize a local credential refusal or Keeper's exact run-bound holder refusal.
    pub(crate) fn admission_refusal(&self, output: &Output) -> Option<String> {
        if output.status.success() {
            return None;
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut reasons = stderr
            .lines()
            .filter_map(|line| line.strip_prefix("keeper outbox: "));
        match reasons.find(|reason| {
            matches!(
                *reason,
                DISPATCHER_CREDENTIAL_ERROR | RUN_BOUND_REVIEW_HOLDER
            )
        }) {
            Some(DISPATCHER_CREDENTIAL_ERROR) => return Some(credential_refusal()),
            Some(RUN_BOUND_REVIEW_HOLDER) => {}
            _ => return None,
        }
        let instruction = if self.explicit_file {
            "selects the holder. Point it at an independent dispatcher's token file."
        } else {
            "is unset. Set it to an independent dispatcher's token file."
        };
        Some(format!(
            "Use a separate dispatcher login to deliver split reviews of this item. {DISPATCHER_TOKEN_FILE} {instruction}"
        ))
    }
}

/// Describe a selected credential refusal without exposing the path or contents.
fn credential_refusal() -> String {
    format!("{DISPATCHER_TOKEN_FILE} must name a readable private token file that stays the same during review")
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
