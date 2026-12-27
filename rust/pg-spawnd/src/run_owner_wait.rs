//! Poll run records within a shared deadline, reusing each owner view within a pass.
use super::{settled, View, QUERY_BUDGET};
use crate::{errors::ToolError, records};
use pg_worker_core::run::{
    record::{run_dir, valid_run_id},
    review_signal::is_origin_copy,
};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    io,
    path::Path,
    time::{Duration, Instant},
};

struct Pass<'a> {
    state: &'a Path,
    local: bool,
    budget: Duration,
    began: Instant,
    view: Option<View>,
}

impl<'a> Pass<'a> {
    /// Start a read pass with a lazy owner refresh shared by all leaves.
    fn new(state: &'a Path, local: bool, budget: Duration) -> Self {
        Self {
            state,
            local,
            budget,
            began: Instant::now(),
            view: None,
        }
    }

    /// Read the receipt again after transport so concurrent dispatcher writes are visible.
    fn read(&mut self, id: &str) -> Result<Value, ToolError> {
        let row = records::read_local_record(self.state, id)?;
        if self.local || !is_origin_copy(&row) {
            return Ok(row);
        }
        let view = self.view.get_or_insert_with(|| {
            View::refresh(
                self.state,
                self.budget
                    .saturating_sub(self.began.elapsed())
                    .min(QUERY_BUDGET),
            )
        });
        let record = records::read_local_record(self.state, id)?;
        let projected = view.project(record.clone());
        if !settled(&projected) && self.began.elapsed() < self.budget {
            super::polling::request_refresh(self.state);
        }
        if let Ok(directory) = run_dir(self.state, id) {
            return Ok(super::polling::settle(
                self.state,
                &directory.join("record.json"),
                &record,
                projected,
                self.budget
                    .saturating_sub(self.began.elapsed())
                    .min(QUERY_BUDGET),
            ));
        }
        Ok(projected)
    }

    /// Recover a missing continuation through the native receipt's bound target.
    fn read_continuation(&mut self, id: &str, parent: &Value) -> Result<(Value, bool), ToolError> {
        match self.read(id) {
            Err(ToolError::Value(ref message))
                if message == "unknown run id"
                    && !self.local
                    && parent["run_kind"] == "native-codex"
                    && parent["overflow_remote"] == true => {}
            result => return result.map(|row| (row, true)),
        }
        let host = parent["host"]
            .as_str()
            .filter(|host| super::valid_label(host))
            .ok_or_else(|| ToolError::Value("missing writer continuation owner".into()))?;
        let directory =
            run_dir(self.state, id).map_err(|error| ToolError::Value(error.to_string()))?;
        let binding = json!({
            "run_id": id, "host": host, "role": parent["role"], "run_kind": "native-codex",
            "origin_receipt": true, "overflow_remote": true, "status": "unknown",
            "receipt_outstanding": true, "batch_registration_receipt": true,
            "placed_checkout": parent["placed_checkout"], "placement": parent["placement"],
            "overflow_reason": parent["overflow_reason"],
        });
        let remaining = self.budget.saturating_sub(self.began.elapsed());
        match records::save_initial_receipt(self.state, &directory, &binding, remaining) {
            Ok(_) => self.read(id).map(|row| (row, true)),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => match self.read(id) {
                Err(ToolError::Value(message)) if message == "unknown run id" => {
                    Ok((binding, false))
                }
                result => result.map(|row| (row, true)),
            },
            Err(error) => Err(ToolError::Internal(error.to_string())),
        }
    }

    /// Follow completed continuations using the same owner view and detect cycles.
    fn follow(
        &mut self,
        current: &mut String,
        seen: &mut HashSet<String>,
    ) -> Result<Value, ToolError> {
        let mut row = self.read(current)?;
        while has_child(&row) {
            let child = row["child_run_id"]
                .as_str()
                .filter(|id| valid_run_id(id))
                .ok_or_else(|| ToolError::Value("invalid writer continuation run id".into()))?;
            if seen.contains(child) {
                return Err(ToolError::Value(format!(
                    "cyclic writer continuation at {child}"
                )));
            }
            let (next, bound) = self.read_continuation(child, &row)?;
            if !bound {
                return Ok(next);
            }
            *current = child.to_owned();
            seen.insert(current.clone());
            row = next;
        }
        Ok(row)
    }
}

/// Read one local record or the latest owner projection of a dispatcher receipt.
pub(crate) fn read(
    state: &Path,
    id: &str,
    local: bool,
    budget: Duration,
) -> Result<Value, ToolError> {
    Pass::new(state, local, budget).read(id)
}

/// Wait for the last run in a continuation chain to settle or the budget to expire.
pub(crate) fn wait(
    state: &Path,
    id: &str,
    local: bool,
    timeout: Option<Duration>,
) -> Result<Value, ToolError> {
    let began = Instant::now();
    let mut current = id.to_owned();
    let mut seen = HashSet::from([current.clone()]);
    loop {
        let remaining = timeout.map(|limit| limit.saturating_sub(began.elapsed()));
        let row = Pass::new(state, local, remaining.unwrap_or(QUERY_BUDGET))
            .follow(&mut current, &mut seen)?;
        if settled(&row) || timeout.is_some_and(|limit| began.elapsed() >= limit) {
            return Ok(row);
        }
        let interval = poll_interval(is_origin_copy(&row));
        let remaining = timeout.map_or(interval, |limit| limit.saturating_sub(began.elapsed()));
        std::thread::sleep(interval.min(remaining));
    }
}

/// Poll every admitted leaf on each pass and retain the last observation at the deadline.
pub(crate) fn wait_spawn(
    state: &Path,
    row: &mut Value,
    timeout: Duration,
) -> Result<(), ToolError> {
    let mut leaves = Vec::new();
    spawn_leaves(row, &mut leaves);
    let began = Instant::now();
    let mut remaining = timeout;
    while !remaining.is_zero() {
        let mut pass = Pass::new(state, false, remaining);
        let mut pending = false;
        let mut remote = false;
        for leaf in &mut leaves {
            if spawn_pending(leaf) {
                if let Some(id) = leaf["run_id"].as_str() {
                    let mut current = id.to_owned();
                    let mut seen = HashSet::from([current.clone()]);
                    **leaf = pass.follow(&mut current, &mut seen)?;
                    pending |= spawn_pending(leaf);
                    remote |= is_origin_copy(leaf);
                }
            }
        }
        if !pending {
            break;
        }
        std::thread::sleep(poll_interval(remote).min(timeout.saturating_sub(began.elapsed())));
        remaining = timeout.saturating_sub(began.elapsed());
    }
    Ok(())
}

/// Collect the admitted runs without changing the surrounding receipts.
fn spawn_leaves<'a>(row: &'a mut Value, leaves: &mut Vec<&'a mut Value>) {
    let group = ["seats", "writers"]
        .into_iter()
        .find(|key| row[*key].as_array().is_some_and(|rows| !rows.is_empty()));
    if let Some(group) = group {
        for child in row[group].as_array_mut().expect("spawn group") {
            spawn_leaves(child, leaves);
        }
    } else {
        leaves.push(row);
    }
}

/// A queued launch and an immediate final legacy acknowledgement need no spawn polling.
fn spawn_pending(row: &Value) -> bool {
    has_child(row)
        || row["status"] != "queued"
            && !settled(row)
            && (row["status"] == "running"
                || row["run_kind"] == "native-codex"
                || row["receipt_outstanding"] == true
                || row.get("ended").is_some()
                || row["status"] == "unknown")
}

/// Only a completed parent can direct a wait to a continuation.
fn has_child(row: &Value) -> bool {
    row["status"] == "completed" && !row["child_run_id"].is_null() && row["child_run_id"] != ""
}

/// Remote observations are paced to avoid saturating the bounded fan-out.
fn poll_interval(remote: bool) -> Duration {
    if remote {
        Duration::from_secs(1)
    } else {
        Duration::from_millis(20)
    }
}

#[cfg(test)]
#[test]
fn wait_retries_a_continuation_binding_held_by_another_call() {
    use pg_worker_core::{lockfile::lock_private, run::lifecycle};
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let parent = run_dir(state, "run-parent").unwrap().join("record.json");
    lifecycle::publish(
        state,
        &parent,
        &json!({
            "run_id":"run-parent","host":"fixture-owner","status":"completed","ended":1,
            "run_kind":"native-codex","overflow_remote":true,"child_run_id":"run-child",
            "owner_freshness":"current","receipt_complete":true,
        }),
    )
    .unwrap();
    let child = run_dir(state, "run-child").unwrap();
    pg_worker_core::run::record_io::ensure_private_dir(&child).unwrap();
    let guard = lock_private(&child.join("record.json.lock"), Duration::ZERO).unwrap();
    let follow = |budget| {
        let mut pass = Pass::new(state, false, budget);
        pass.view = Some(View::default());
        let mut current = String::from("run-parent");
        let mut seen = HashSet::from([current.clone()]);
        pass.follow(&mut current, &mut seen)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))
    };
    let pending = follow(Duration::ZERO);
    assert_eq!(pending["run_id"], "run-child");
    assert_eq!(pending["status"], "unknown");

    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            lifecycle::publish(
                state,
                &child.join("record.json"),
                &json!({
                    "run_id":"run-child","status":"completed","ended":2,
                }),
            )
            .unwrap();
            drop(guard);
        });
        let completed = follow(Duration::from_secs(2));
        assert_eq!(completed["run_id"], "run-child");
        assert_eq!(completed["status"], "completed");
    });
}
