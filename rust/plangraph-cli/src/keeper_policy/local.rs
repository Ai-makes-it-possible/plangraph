//! Bind local evidence to trusted, successful check records.

use pg_worker_core::host_command;
use serde_json::{json, Value};
use std::{path::Path, process::Command, time::Duration};

/// Convert CLI flags to the only claim fields used by the local verifier.
pub(super) fn reference(input: &Value) -> Value {
    Value::Object(
        ["commit", "host", "run_id"]
            .into_iter()
            .filter_map(|key| input[key].as_str().map(|value| (key.into(), json!(value))))
            .collect(),
    )
}

/// Validate the lowercase hexadecimal spelling of a Git object or output hash.
fn hex(text: &str, lengths: &[usize]) -> bool {
    lengths.contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Confirm the exact object still exists in the registered repository, without replace objects.
fn commit_exists(repo: &Path, commit: &str) -> bool {
    host_command::output(
        Command::new("git").current_dir(repo).args([
            "--no-replace-objects",
            "cat-file",
            "-e",
            &format!("{commit}^{{commit}}"),
        ]),
        Duration::from_secs(5),
    )
    .is_ok()
}

/// Compare the claim with the record fetched from the Keeper's protected spawner mirror.
fn check(input: &Value, reference: &Value) -> Result<(), &'static str> {
    let commit = reference["commit"]
        .as_str()
        .filter(|sha| hex(sha, &[40, 64]))
        .ok_or("local requires a full lowercase commit sha")?;
    let (Some(host), Some(run)) = (reference["host"].as_str(), reference["run_id"].as_str()) else {
        return Err("local requires a host and a spawner check run id");
    };
    let record = &input["record"];
    if record["host"] != host
        || record["run_id"] != run
        || input["item"].as_str().is_none()
        || record["item_key"] != input["item"]
        || record["head_sha"] != commit
    {
        return Err("local check record does not bind this host, run, item and commit");
    }
    if record["role"] != "check"
        || record["run_kind"] != "check"
        || record["status"] != "completed"
        || record["check_preflight"] != "ok"
        || record["exit_code"].as_i64() != Some(0)
        || !record["check_output_hash"]
            .as_str()
            // CheckRole writes a 64-bit FNV fingerprint before the mirror redacts the tail.
            .is_some_and(|hash| hex(hash, &[16]))
        || !record["checks"].as_array().is_some_and(|checks| {
            !checks.is_empty() && checks.iter().all(|check| check["rc"].as_i64() == Some(0))
        })
    {
        return Err("local requires a completed, successful spawner check with recorded output");
    }
    if !input["repo"]
        .as_str()
        .is_some_and(|repo| commit_exists(Path::new(repo), commit))
    {
        return Err("local check commit does not exist in the registered repository");
    }
    Ok(())
}

/// Return a verification result with a reference containing only the bound fields.
pub(super) fn verify(input: &Value) -> Value {
    let reference = reference(&input["ref"]);
    match check(input, &reference) {
        Ok(()) => {
            json!({"ok": true, "detail": "verified successful spawner check", "ref": reference})
        }
        Err(reason) => json!({"ok": false, "detail": reason, "ref": reference}),
    }
}
