//! The typed seat view of a registry whose peers have not opted in.
use pg_worker_core::{
    admission::live,
    host_projection,
    hosts::{host_row, same_name, HostRegistry},
};
use serde_json::{json, Value};
use std::{io::ErrorKind, path::Path};

/// Keep the full route contract whenever a peer opts in to seat placement.
pub(in crate::place) fn load(path: &Path, home: &Path) -> Result<(HostRegistry, bool), String> {
    let document = host_projection::read_file(path).map_err(|error| error.to_string())?;
    placement_registry(document, home)
}

/// A forwarded arrival can sample its named destination even without a local route entry.
pub(super) fn load_target(
    path: &Path,
    home: &Path,
    state: &Path,
    target: &str,
    request: &super::Request,
) -> Result<(HostRegistry, bool), String> {
    let document = match host_projection::read_file(path) {
        Ok(document)
            if document["hosts"].as_array().is_some_and(Vec::is_empty)
                && (document["self"].is_null() || document["self"] == target) =>
        {
            target_document(state, target, request)
        }
        Ok(document) => document,
        Err(host_projection::ProjectionError::Read(error))
            if error.kind() == ErrorKind::NotFound =>
        {
            target_document(state, target, request)
        }
        Err(error) => return Err(error.to_string()),
    };
    placement_registry(document, home)
}

/// Supply only the local sampling route and the caller's existing admission memory limits.
fn target_document(state: &Path, target: &str, request: &super::Request) -> Value {
    let role = match request.role.as_str() {
        "check" => "implement",
        "orchestrate" => "session",
        role => role,
    };
    let (ramp, floor) = request.local_memory;
    json!({"version": 1, "self": target, "hosts": [{
        "id": target, "transport": "local", "state_dir": state,
        "os": if cfg!(windows) { "windows" } else { "linux" },
        "roles": [role], "repos": {}, "session_mb": ramp,
        "caps": {"max_runs": 1, "max_writers": 0, "max_seats": 0,
                 "max_sessions": 1, "mem_floor_mb": floor},
        "warmup": {"warmup_s": 1, "ramp_mb": {(role): ramp}},
    }]})
}

/// Normalize legacy seat registries before validating their placement fields.
fn placement_registry(mut document: Value, home: &Path) -> Result<(HostRegistry, bool), String> {
    let local = document["self"]
        .as_str()
        .and_then(|name| host_row(&document, name));
    let local_only = local.is_some_and(|local| {
        let Some(id) = local["id"].as_str() else {
            return false;
        };
        document["hosts"].as_array().is_some_and(|hosts| {
            !hosts.iter().any(|row| {
                row["remote_placement"] == true
                    && !row["id"].as_str().is_some_and(|other| same_name(other, id))
            })
        })
    });
    if let Some(local) = local.filter(|_| local_only) {
        let mut local = local.clone();
        complete_local_seat(&mut local);
        document["hosts"] = json!([local]);
        // Public repositories may live exclusively on closed peers.
        if document["public_repos"]
            .as_array()
            .is_some_and(|repos| repos.iter().all(Value::is_string))
        {
            document["public_repos"] = json!([]);
        }
    }
    live::registry_from_document(document, home).map(|registry| (registry, local_only))
}

/// Supply omitted fleet metadata for legacy local seats while retaining their resource policy.
fn complete_local_seat(local: &mut Value) {
    if let Some(row) = local.as_object_mut() {
        row.entry("aliases").or_insert_with(|| json!([]));
        row.entry("repos").or_insert_with(|| json!({}));
        row.entry("session_mb").or_insert(json!(1));
    }
    if let Some(caps) = local["caps"].as_object_mut() {
        let max_runs = ["max_writers", "max_seats"]
            .into_iter()
            .filter_map(|key| caps.get(key).and_then(Value::as_u64))
            .fold(1, u64::max);
        caps.entry("max_runs").or_insert(json!(max_runs));
        for key in ["max_writers", "max_seats", "max_sessions"] {
            caps.entry(key).or_insert(json!(0));
        }
    }
    if let Some(warmup) = local["warmup"].as_object_mut() {
        warmup.entry("warmup_s").or_insert(json!(1));
    }
    if let Some(repos) = local["repos"].as_object_mut() {
        for repo in repos.values_mut().filter_map(Value::as_object_mut) {
            if let Some(root) = repo.get("root").cloned() {
                repo.entry("worktrees_root").or_insert(root);
            }
            repo.entry("remote").or_insert_with(|| json!(""));
            repo.entry("import_roots").or_insert_with(|| json!([]));
            repo.entry("cache_env").or_insert_with(|| json!({}));
        }
    }
}
