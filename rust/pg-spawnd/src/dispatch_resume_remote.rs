//! Call a writer's registered owner and project its acknowledged round.

use pg_worker_core::{
    host_command,
    hosts::{HostEntry, Os, Transport},
    remote_steps::{Plan, Receipt, Step},
    run::{lifecycle::publish_recovered, record::new_run_id, review_signal::is_origin_copy},
};
use serde_json::{json, Value};
use std::{path::Path, process::Command, time::Duration};

const UNAVAILABLE: &str = "resume acknowledgement unavailable; retry the same request";

fn request(
    host: &HostEntry,
    id: &str,
    body: &str,
    receipt: Receipt,
) -> Result<(Command, Plan), String> {
    if host.os != Os::Linux || host.transport != Transport::Ssh {
        return Err(UNAVAILABLE.into());
    }
    let route = host.ssh_route().ok_or(UNAVAILABLE)?;
    let mut command = host_command::ssh(&route).map_err(|_| UNAVAILABLE)?;
    if let Some(distro) = &host.wsl_distro {
        let path = host.env.get("PATH").map(String::as_str);
        command.args(host_command::wsl_exec(distro, path).map_err(|_| UNAVAILABLE)?);
    }
    command.args(["pg-spawnd", "steps"]);
    let repo = host.repo("plangraph").ok_or(UNAVAILABLE)?;
    let plan = Plan {
        host_env_defaults: host.wsl_distro.is_some() && host.env.contains_key("PATH"),
        env_file: None,
        cwd: Some(repo.root.clone()),
        keep_going: false,
        steps: vec![Step {
            argv: Some(vec![
                "pg-spawnd".into(),
                "resume-local".into(),
                id.into(),
                "--state".into(),
                host.state_dir.clone(),
            ]),
            env: [(
                "PYTHONPATH".into(),
                format!("{}/src", repo.root.trim_end_matches('/')),
            )]
            .into(),
            stdin_text: Some(body.into()),
            stdin_hex: None,
            write_file: None,
            ensure_commit: None,
            receipt: Some(receipt),
            cwd: None,
            fail_code: None,
            merge_stderr: false,
        }],
    };
    Ok((command, plan))
}

fn receipt_body(bytes: &[u8], receipt: &Receipt) -> Option<Value> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut start = 0;
    let (mut begin, mut end) = (None, None);
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        let next = start + raw.len();
        if line == receipt.begin && begin.replace(next).is_some() {
            return None;
        }
        if line == receipt.end && end.replace(start).is_some() {
            return None;
        }
        start = next;
    }
    serde_json::from_str(text.get(begin?..end?)?).ok()
}

pub(super) fn call(id: &str, prior: &Value, body: &str) -> Result<(i32, Vec<u8>), String> {
    let call = || -> Result<Value, String> {
        let registry = crate::worker_liveness::registry()?;
        let host = registry
            .resolve(prior["host"].as_str().ok_or(UNAVAILABLE)?)
            .filter(|host| host.id != registry.self_host().id)
            .ok_or(UNAVAILABLE)?;
        let nonce = new_run_id();
        let receipt = Receipt {
            begin: format!("PLANGRAPH_RECEIPT_{nonce}_BEGIN"),
            end: format!("PLANGRAPH_RECEIPT_{nonce}_END"),
        };
        let (mut command, plan) = request(host, id, body, receipt)?;
        host_command::isolate_git(&mut command);
        let input = serde_json::to_string(&plan).map_err(|_| UNAVAILABLE)?;
        let (code, bytes, _) =
            crate::adapter::run_command_input(command, Duration::from_secs(10), Some(&input))
                .map_err(|_| UNAVAILABLE)?;
        let receipt = plan.steps[0].receipt.as_ref().ok_or(UNAVAILABLE)?;
        let mut ack = (code == 0)
            .then(|| receipt_body(&bytes, receipt))
            .flatten()
            .filter(|ack| ack["run_id"] == id && ack["ok"].is_boolean())
            .ok_or(UNAVAILABLE)?;
        if let Some(reason) = ack["error"].as_str() {
            ack["error"] = json!(pg_worker_core::redact::redact(reason));
        }
        Ok(ack)
    };
    let response = call().unwrap_or_else(|_| json!({"run_id":id, "ok":false, "error":UNAVAILABLE}));
    serde_json::to_vec(&response)
        .map(|bytes| (0, bytes))
        .map_err(|_| UNAVAILABLE.into())
}

fn current(path: &Path, prior: &Value) -> Result<Value, String> {
    let row = crate::records::read_record_file(path).map_err(|_| UNAVAILABLE)?;
    if !is_origin_copy(&row)
        || [
            "run_id",
            "host",
            "session_id",
            "cwd",
            "generation",
            "run_kind",
            "role",
        ]
        .iter()
        .any(|key| row[*key] != prior[*key])
    {
        return Err("origin receipt binding changed during resume".into());
    }
    Ok(row)
}

/// Publish only against the ended receipt read before the request. A newer owner observation wins.
pub(super) fn project(path: &Path, prior: &Value, ack: &Value) -> Result<Value, String> {
    let round = ack["resume_number"].as_u64().ok_or(UNAVAILABLE)?;
    let reached = |row: &Value| {
        row["resume_number"]
            .as_u64()
            .is_some_and(|seen| seen >= round)
    };
    let row = current(path, prior)?;
    if reached(&row) {
        return Ok(row);
    }
    if row != *prior {
        return Err(UNAVAILABLE.into());
    }
    let mut running = row.clone();
    let fields = running.as_object_mut().ok_or(UNAVAILABLE)?;
    let previous_head = &row["final_head"];
    for key in ["review", "fast_checks", "review_base"] {
        if row[key].is_object()
            && row[key]
                .get("head")
                .is_some_and(|head| head == previous_head)
        {
            fields.remove(key);
        }
    }
    for key in [
        "ended",
        "exit_code",
        "reason",
        "error",
        "result",
        "status_line",
        "final_head",
        "round_stop",
        "round_counts",
        "review_test_status",
        "pushed",
        "push_failures",
        "ledger_error",
        "remote_query_error",
        "remote_process",
        "quota_limited",
        "quota_record_error",
        "pid",
        "pid_start",
        "job_id",
        "job_name",
        "escapees",
    ] {
        fields.remove(key);
    }
    fields.retain(|key, _| !key.starts_with("supervisor_"));
    for (key, value) in [
        ("status", json!("running")),
        ("started", ack["started"].clone()),
        ("overflow_remote", json!(true)),
        ("origin_receipt", json!(true)),
        ("resume_number", json!(round)),
        ("review_rounds", json!(0)),
        (
            "resume_from",
            json!({"head":previous_head,"status":row["status"],"started":row["started"],
            "ended":row["ended"],"exit_code":row["exit_code"]}),
        ),
    ] {
        fields.insert(key.into(), value);
    }
    let state = path.ancestors().nth(3).ok_or(UNAVAILABLE)?;
    publish_recovered(state, path, &row, &running).map_err(|_| UNAVAILABLE)?;
    let saved = current(path, prior)?;
    reached(&saved)
        .then_some(saved)
        .ok_or_else(|| UNAVAILABLE.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_receipt_requires_unique_ordered_markers() {
        let receipt = Receipt {
            begin: "BEGIN".into(),
            end: "END".into(),
        };
        let body = r#"{"ok":true,"run_id":"run-fixture"}"#;
        assert_eq!(
            receipt_body(
                format!("banner\r\nBEGIN\r\n{body}\r\nEND\r\ntrailer").as_bytes(),
                &receipt
            )
            .unwrap()["run_id"],
            "run-fixture",
        );
        for invalid in [
            format!("BEGIN\n{body}\nEND\nEND"),
            format!("BEGIN\nBEGIN\n{body}\nEND"),
            format!("END\n{body}\nBEGIN"),
            format!("BEGIN\n{body}"),
        ] {
            assert!(receipt_body(invalid.as_bytes(), &receipt).is_none());
        }
    }

    #[test]
    fn origin_resume_preserves_a_newer_outcome_and_rejects_a_changed_binding() {
        let state = tempfile::tempdir().unwrap();
        let directory = state.path().join("runs/run-fixture");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("record.json");
        let prior = json!({"run_id":"run-fixture","host":"owner","origin_receipt":true,
            "session_id":"fixture","role":"implement","run_kind":"native-codex","cwd":"/fixture/repo",
            "status":"failed","resume_number":2,"ended":10});
        let ack = json!({"ok":true,"run_id":"run-fixture","resume_number":3,"started":12});
        let mut current = prior.clone();
        current["resume_number"] = json!(3);
        current["status"] = json!("completed");
        current["ended"] = json!(14);
        std::fs::write(&path, current.to_string()).unwrap();
        assert_eq!(project(&path, &prior, &ack).unwrap(), current);
        current["session_id"] = json!("different");
        std::fs::write(&path, current.to_string()).unwrap();
        assert!(project(&path, &prior, &ack)
            .unwrap_err()
            .contains("binding changed"));
        assert_eq!(crate::records::read_record_file(&path).ok(), Some(current));
    }

    #[test]
    fn wsl_resume_uses_the_guest_steps_runner_with_the_registered_paths() {
        let host: HostEntry = serde_json::from_value(json!({
            "id":"fixture","aliases":[],"transport":"ssh","ssh_target":"fixture-hop",
            "os":"linux","wsl_distro":"Fixture","state_dir":"/fixture/state",
            "env":{"PATH":"/fixture/bin:/usr/bin"},"session_mb":32,"roles":["implement"],
            "caps":{"max_runs":2,"max_sessions":2,"max_writers":1,"max_seats":1,"mem_floor_mb":64},
            "warmup":{"warmup_s":1,"ramp_mb":{}},
            "repos":{"plangraph":{"root":"/fixture/checkout","worktrees_root":"/fixture/worktrees",
                "remote":"origin","import_roots":["src"],"cache_env":{}}},
        }))
        .unwrap();
        let receipt = Receipt {
            begin: "BEGIN".into(),
            end: "END".into(),
        };
        let (command, plan) = request(&host, "run-fixture", "request", receipt).unwrap();
        let argv = command.get_args().collect::<Vec<_>>();
        assert_eq!(
            &argv[6..],
            &[
                "wsl.exe",
                "--distribution",
                "Fixture",
                "--exec",
                "/usr/bin/env",
                "PATH=/fixture/bin:/usr/bin",
                "pg-spawnd",
                "steps"
            ]
        );
        assert_eq!(plan.cwd.as_deref(), Some("/fixture/checkout"));
        assert!(plan.host_env_defaults);
        assert_eq!(plan.steps[0].stdin_text.as_deref(), Some("request"));
        assert_eq!(plan.steps[0].argv.as_ref().unwrap()[4], "/fixture/state");
    }
}
