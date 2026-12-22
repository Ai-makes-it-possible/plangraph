//! Bind a native Sol verdict to the model recorded by its own Codex session.
use crate::launch::LaunchSpec;
use chrono::{DateTime, Utc};
use pg_worker_core::review_split::{CODEX_REVIEW_LEG, CODEX_REVIEW_MODEL};
use pg_worker_core::run::record::{RunRecord, Status};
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
    head: String,
    scope: Value,
    card: String,
}

pub(crate) type Witnesses = (Option<crate::gateway_witness::Attempt>, Option<Attempt>);

pub(crate) fn native_sol(leg: &Value) -> bool {
    leg["harness"] == "codex" && leg["id"] == CODEX_REVIEW_LEG
}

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
        || !native_sol(leg)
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
    /// Request Codex event output and remember the job and scope before execution.
    pub(crate) fn prepare(
        launch: &mut LaunchSpec,
        leg: &Value,
        job: &str,
        record: &Value,
    ) -> Option<Self> {
        if record["role"] != "review"
            || !native_sol(leg)
            || launch.argv.get(1).map(String::as_str) != Some("exec")
        {
            return None;
        }
        if !launch.argv.iter().any(|arg| arg == "--json") {
            launch.argv.insert(2, "--json".into());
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
            head: record["head_sha"].as_str()?.into(),
            scope: record["review_group"].clone(),
            card: record["card_hash"].as_str()?.into(),
        })
    }

    /// Record a witness only after matching the completed attempt to a fresh rollout.
    pub(crate) fn record(&self, record: &mut RunRecord, attempt: u32) {
        let field = |key: &str| record.get(key).and_then(Value::as_str);
        if field("job_id") != Some(self.job.as_str())
            || field("head_sha") != Some(self.head.as_str())
            || field("card_hash") != Some(self.card.as_str())
            || record.get("review_group").unwrap_or(&Value::Null) != &self.scope
        {
            return;
        }
        let Some(session) = record
            .get("stdout_tail")
            .and_then(Value::as_str)
            .and_then(completed_session)
        else {
            return;
        };
        let paths = pg_session_resume::system::codex_rollouts_in(&self.home, &session);
        let [path] = paths.as_slice() else { return };
        let Some(model) = self.session_model(path, &session) else {
            return;
        };
        if model != CODEX_REVIEW_MODEL {
            return;
        }
        record.set("served_model", json!(model));
        record.set("served_family", json!("openai"));
        record.set("witness_kind", json!("codex_session"));
        record.set("served_witness_reason", json!("codex session turn context"));
        record.set(
            "codex_session_witness",
            json!({"session":session,"model":model,"attempt":attempt,
                   "job_id":self.job,"head":self.head,"scope":self.scope,"card_hash":self.card}),
        );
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
                Some("turn_context") if model.is_none() && self.at_cwd(&event["payload"]) => {
                    model = Some(event["payload"]["model"].as_str()?.to_owned());
                }
                Some("turn_context") => return None,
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

fn completed_session(output: &str) -> Option<String> {
    let mut events = output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok());
    let start = events.next()?;
    let id = start["thread_id"].as_str()?;
    if start["type"] != "thread.started" || !valid_session(id) {
        return None;
    }
    let mut completed = false;
    for event in events {
        match event["type"].as_str() {
            Some("thread.started" | "turn.failed") => return None,
            Some("turn.completed") if !completed => completed = true,
            Some("turn.completed") => return None,
            _ => {}
        }
    }
    completed.then(|| id.to_owned())
}

fn valid_session(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

#[cfg(test)]
#[path = "codex_review_witness_tests.rs"]
mod tests;
