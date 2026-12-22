//! Bind a native Sol verdict to the model recorded by its own Codex session.
use crate::launch::LaunchSpec;
use chrono::{DateTime, Utc};
use pg_worker_core::{
    review_split::{native_sol_review, parse_head_line_text, CODEX_REVIEW_MODEL},
    review_text::record_answer,
    run::record::{RunRecord, Status},
};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(crate) struct Attempt {
    home: PathBuf,
    cwd: PathBuf,
    started: DateTime<Utc>,
    job: String,
    head: Option<String>,
    scope: Value,
    card: String,
}

pub(crate) type Witnesses = (Option<crate::gateway_witness::Attempt>, Option<Attempt>);

/// Return an availability diagnostic if a completed native Sol run lacks proof.
pub(crate) fn finish(
    attempt: Option<&Attempt>,
    record: &mut RunRecord,
    status: Status,
    leg: &Value,
    number: u32,
) -> Option<&'static str> {
    if status != Status::Completed
        || record.get("role").and_then(Value::as_str) != Some("review")
        || !native_sol_review(leg)
    {
        return None;
    }
    if let Some(attempt) = attempt {
        attempt.record(record, number);
    }
    record
        .get("codex_session_witness")
        .is_none_or(Value::is_null)
        .then_some("no_verdict: Codex session model unwitnessed")
}

impl Attempt {
    /// Remember the job and scope without modifying the native launch.
    pub(crate) fn prepare(
        launch: &LaunchSpec,
        leg: &Value,
        job: &str,
        record: &Value,
    ) -> Option<Self> {
        if record["role"] != "review"
            || !native_sol_review(leg)
            || launch.argv.get(1).map(String::as_str) != Some("exec")
        {
            return None;
        }
        let home = launch
            .env
            .get("CODEX_HOME")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                launch
                    .env
                    .get("HOME")
                    .or_else(|| launch.env.get("USERPROFILE"))
                    .map(|home| Path::new(home).join(".codex"))
            })?;
        Some(Self {
            home: launch.cwd.join(home),
            cwd: launch.cwd.canonicalize().ok()?,
            started: SystemTime::now().into(),
            job: job.into(),
            head: record["head_sha"].as_str().map(str::to_owned),
            scope: record["review_group"].clone(),
            card: record["card_hash"].as_str()?.into(),
        })
    }

    /// Record a witness only after matching the completed attempt to a fresh rollout.
    pub(crate) fn record(&self, record: &mut RunRecord, attempt: u32) {
        let field = |key: &str| record.get(key).and_then(Value::as_str);
        if field("job_id") != Some(self.job.as_str())
            || field("head_sha") != self.head.as_deref()
            || field("card_hash") != Some(self.card.as_str())
            || record.get("review_group").unwrap_or(&Value::Null) != &self.scope
        {
            return;
        }
        let Some(session) = record.get("codex_session_id").and_then(Value::as_str) else {
            return;
        };
        let paths = pg_session_resume::system::codex_rollouts_in(&self.home, session);
        let [path] = paths.as_slice() else { return };
        let Some(model) = self.session_model(path, session) else {
            return;
        };
        if model != CODEX_REVIEW_MODEL {
            return;
        }
        let proof = json!({
            "session":session,"model":model,"attempt":attempt,
            "job_id":self.job,"head":self.head,"scope":self.scope,"card_hash":self.card,
        });
        record.set("served_model", json!(model));
        record.set("served_family", json!("openai"));
        record.set("witness_kind", json!("codex_session"));
        record.set("served_witness_reason", json!("codex session turn context"));
        record.set("codex_session_witness", proof);
        if let Some(head) = &self.head {
            let answered =
                record_answer(&record.to_value()).and_then(|answer| parse_head_line_text(&answer));
            if answered.as_ref() == Some(head) {
                record.set("finish_reason", json!("stop"));
                record.set(
                    "completion",
                    json!({"head_sha":head,"finish_reason":"stop"}),
                );
            }
        }
    }

    fn session_model(&self, path: &Path, session: &str) -> Option<String> {
        let metadata = fs::symlink_metadata(path).ok()?;
        const LIMIT: u64 = 32 * 1024 * 1024;
        if !metadata.is_file() || metadata.len() >= LIMIT {
            return None;
        }
        let mut lines = BufReader::new(File::open(path).ok()?.take(LIMIT)).lines();
        let meta: Value = serde_json::from_str(&lines.next()?.ok()?).ok()?;
        let started = DateTime::parse_from_rfc3339(meta["timestamp"].as_str()?).ok()?;
        if meta["type"] != "session_meta"
            || meta["payload"]["id"] != session
            || !self.at_cwd(&meta["payload"])
            || started.timestamp_millis() < self.started.timestamp_millis()
        {
            return None;
        }
        let mut model = None;
        for line in lines {
            let event: Value = serde_json::from_str(&line.ok()?).ok()?;
            match event["type"].as_str() {
                Some("session_meta") => return None,
                Some("turn_context") => {
                    let turn = &event["payload"];
                    let observed = turn["model"].as_str()?;
                    if !self.at_cwd(turn)
                        || model.get_or_insert_with(|| observed.to_owned()).as_str() != observed
                    {
                        return None;
                    }
                }
                _ => {}
            }
        }
        model
    }

    fn at_cwd(&self, payload: &Value) -> bool {
        payload["cwd"]
            .as_str()
            .and_then(|cwd| Path::new(cwd).canonicalize().ok())
            .is_some_and(|cwd| cwd == self.cwd)
    }
}

#[cfg(test)]
#[path = "codex_review_witness_tests.rs"]
mod tests;
