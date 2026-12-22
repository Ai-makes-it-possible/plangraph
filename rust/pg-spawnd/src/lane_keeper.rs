//! Keeper's open-lane read of an item: the branches the Keeper host sees for a key, which
//! another host may have pushed before this checkout fetched them.

use crate::lane_guard::{refuse_held, Lane, Refusal};
use pg_worker_core::spec_gate::enforced_by_default;
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Reads `show` for an item key from the Keeper.
pub(crate) type Fetch = Box<dyn Fn(&str) -> Result<Value, String> + Send + Sync>;

/// The open lanes of `show`'s `work_exists.lanes`; any malformed value leaves the key unknown.
fn lanes_of(key: &str, show: &Value) -> Result<Vec<Lane>, String> {
    let lanes = &show["work_exists"]["lanes"];
    let Some(names) = lanes.as_array() else {
        return Err(format!("keeper lanes of {key} unknown"));
    };
    names
        .iter()
        .map(|value| {
            let name = value
                .as_str()
                .filter(|name| !name.trim().is_empty() && !name.chars().any(char::is_control))
                .ok_or_else(|| format!("keeper returned an invalid lane for {key}"))?;
            Ok(Lane {
                name: name.to_owned(),
                keys: vec![key.to_owned()],
                source: "keeper",
            })
        })
        .collect()
}

/// Confirm every key against Keeper and return whether an override was needed.
pub fn admit(
    keys: &[String],
    repo: Option<&Path>,
    override_reason: Option<&str>,
) -> Result<bool, Refusal> {
    if keys.is_empty() {
        return Ok(false);
    }
    admit_with(from_env().as_ref(), keys, repo, override_reason)
}

/// [`admit`] over a supplied Keeper source; `None` is an unset `PG_URL`.
pub(crate) fn admit_with(
    fetch: Option<&Fetch>,
    keys: &[String],
    repo: Option<&Path>,
    override_reason: Option<&str>,
) -> Result<bool, Refusal> {
    let Some(fetch) = fetch else {
        // A missing URL is not an older Keeper: an enforcing project cannot start blind.
        unset(keys)?;
        eprintln!("lane guard: local-only (PG_URL unset)");
        return Ok(false);
    };
    let own = repo.and_then(current_branch);
    let override_requested = override_reason.is_some_and(|reason| !reason.trim().is_empty());
    match lanes(fetch, keys, own.as_deref(), override_requested) {
        Err(refusal) if override_requested && refusal.code == "lane_collision" => {
            eprintln!("lane guard: overridden {}", refusal.message);
            Ok(true)
        }
        result => result.map(|()| false),
    }
}

/// Require a current spec or started work of every key before a fresh native writer starts.
pub fn spec_admit(keys: &[String]) -> Result<(), Refusal> {
    if keys.is_empty() {
        return Ok(());
    }
    let Some(fetch) = from_env() else {
        return unset(keys);
    };
    for key in keys {
        match fetch(key) {
            Ok(show) => spec_gate(key, &show)?,
            Err(error) if enforced_by_default(key) => return Err(unavailable(key, &error)),
            Err(error) => eprintln!("spec notice: {key}: gate unreadable: {error}"),
        }
    }
    Ok(())
}

fn unavailable(key: &str, error: &str) -> Refusal {
    Refusal {
        code: "spec_gate_unavailable",
        message: format!("spec_gate_unavailable: {key}: {error}"),
    }
}

fn unset(keys: &[String]) -> Result<(), Refusal> {
    keys.iter()
        .find(|key| enforced_by_default(key))
        .map_or(Ok(()), |key| Err(unavailable(key, "PG_URL is unset")))
}

/// Apply the gate Keeper announces on `show`. A reply without one is an older Keeper.
fn spec_gate(key: &str, show: &Value) -> Result<(), Refusal> {
    let Some(gate) = show.get("spec_gate") else {
        if enforced_by_default(key) {
            // Only a real `show` answer comes from an older Keeper.
            lanes_of(key, show).map_err(|error| unavailable(key, &error))?;
            eprintln!("spec notice: {key}: Keeper announces no spec gate");
        }
        return Ok(());
    };
    let (Some(mode @ ("enforce" | "notice")), Some(admit)) =
        (gate["mode"].as_str(), gate["admit"].as_bool())
    else {
        return Err(unavailable(key, "malformed spec gate reply"));
    };
    if admit {
        return Ok(());
    }
    let code = match gate["code"].as_str() {
        Some("needs_spec") => "needs_spec",
        Some("spec_stale") => "spec_stale",
        _ => "spec_gate_unavailable",
    };
    let detail: String = gate["detail"]
        .as_str()
        .unwrap_or_default()
        .replace(char::is_control, " ");
    let message = format!("{code}: {key}: {detail}");
    if mode == "notice" {
        eprintln!("spec notice: {message}");
        return Ok(());
    }
    Err(Refusal { code, message })
}

/// Only the branch checked out in the launch repository is the writer's own lane.
fn current_branch(repo: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["symbolic-ref", "--quiet", "--short", "HEAD"])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Refuse a remotely held key or an unknown Keeper answer before admitting the request.
fn lanes(
    fetch: &Fetch,
    keys: &[String],
    own: Option<&str>,
    verify_all: bool,
) -> Result<(), Refusal> {
    let mut collision = None;
    for key in keys {
        let unknown = |error: String| Refusal {
            code: "keeper_lanes_unknown",
            message: format!("keeper_lanes_unknown: {key}: {error}"),
        };
        let response = fetch(key).map_err(|error| match enforced_by_default(key) {
            true => unavailable(key, &error),
            false => unknown(error),
        })?;
        spec_gate(key, &response)?;
        let remote = lanes_of(key, &response).map_err(unknown)?;
        let other: Vec<_> = remote
            .into_iter()
            .filter(|lane| {
                let name = lane.name.strip_prefix("refs/heads/").unwrap_or(&lane.name);
                own != Some(name)
            })
            .collect();
        if let Err(refusal) = refuse_held(std::slice::from_ref(key), &other) {
            if !verify_all || refusal.code != "lane_collision" {
                return Err(refusal);
            }
            collision.get_or_insert(refusal);
        }
    }
    collision.map_or(Ok(()), Err)
}

/// An unset PG_URL selects local-only admission. Incomplete configuration is an unknown answer.
fn from_env() -> Option<Fetch> {
    let url = std::env::var_os("PG_URL")?;
    let token_file = std::env::var_os("PG_TOKEN_FILE");
    // Leave time for local admission and process overhead within the caller's 60-second limit.
    let deadline = Instant::now() + Duration::from_secs(45);
    Some(Box::new(move |key| {
        let url = url
            .to_str()
            .filter(|url| !url.is_empty())
            .ok_or("invalid PG_URL")?;
        let token_file = token_file.as_deref().ok_or("PG_TOKEN_FILE is required")?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining < Duration::from_millis(1) {
            return Err("keeper lane admission deadline reached".into());
        }
        show(url, token_file, key, remaining.min(Duration::from_secs(15)))
    }))
}

/// Read the existing show endpoint with the authorization header carried on stdin.
fn show(
    url: &str,
    token_file: &std::ffi::OsStr,
    key: &str,
    timeout: Duration,
) -> Result<Value, String> {
    let token = fs::read_to_string(token_file).map_err(|_| "keeper token file unreadable")?;
    let token = token.trim();
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.=+/".contains(&b))
    {
        return Err("invalid keeper token".into());
    }
    let mut child = Command::new("curl")
        .args([
            "-q",
            "--silent",
            "--fail",
            "--max-time",
            &format!("{:.3}", timeout.as_secs_f64()),
            "--proto",
            "=http,https",
            "--globoff",
            "--config",
            "-",
            "--get",
            "--data-urlencode",
        ])
        .arg(format!("key={key}"))
        .args(["--data-urlencode", "fmt=json"])
        .arg("--")
        .arg(format!("{}/v1/show", url.trim_end_matches('/')))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "cannot execute curl")?;
    child
        .stdin
        .take()
        .ok_or("curl stdin unavailable")?
        .write_all(format!("header = \"Authorization: Bearer {token}\"\n").as_bytes())
        .map_err(|_| "keeper request failed")?;
    let out = child
        .wait_with_output()
        .map_err(|_| "keeper request failed")?;
    if !out.status.success() {
        return Err(format!("keeper unreachable for {key}"));
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "keeper returned invalid JSON".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeper_override_checks_the_keys_after_a_known_collision() {
        let fetch: Fetch = Box::new(|key| {
            if key == "fixture:FIRST" {
                Ok(json!({"work_exists":{"lanes":["lane/first"]}}))
            } else {
                Err("unavailable".into())
            }
        });
        let keys = ["fixture:FIRST".into(), "fixture:SECOND".into()];
        let error = lanes(&fetch, &keys, None, true).unwrap_err();
        assert_eq!(error.code, "keeper_lanes_unknown");
        assert!(error.message.contains("fixture:SECOND"));
    }
}
