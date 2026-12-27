//! The Keeper side of the lane guard: the open lanes of an item (the branches the Keeper host
//! sees for a key, which another host may have pushed before this checkout fetched them), the
//! claim that holds it, and the claim requests of `lane_claim`.

use crate::{
    lane_claim::{holder, leased, Call, Verb},
    lane_guard::{refuse_held, Lane, Refusal},
};
use pg_worker_core::host_command;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs,
    io::{Seek, Write},
    path::Path,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

/// Reads `show` for an item key from the Keeper.
type Fetch = Box<dyn Fn(&str) -> Result<Value, String> + Send + Sync>;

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

/// The claim on `show`'s item as a lane, unless the launcher presents that very claim and its
/// lease still runs.
fn claim_lane(key: &str, show: &Value, presented: &BTreeMap<String, u64>) -> Option<Lane> {
    let epoch = show["epoch"].as_u64();
    let own = epoch.is_some() && presented.get(key).copied() == epoch && leased(show);
    (show["state"] == "claimed" && !own).then(|| Lane {
        name: holder(show),
        keys: vec![key.to_owned()],
        source: "keeper",
    })
}

/// Confirm every key against Keeper and return whether an override was needed. `presented` are
/// the claim epochs the launcher holds.
pub fn admit(
    keys: &[String],
    repo: Option<&Path>,
    override_reason: Option<&str>,
    presented: &BTreeMap<String, u64>,
) -> Result<bool, Refusal> {
    admit_before(
        keys,
        repo,
        override_reason,
        presented,
        Instant::now() + Duration::from_secs(60),
    )
}

/// Read branch and Keeper state without spending time beyond the launch deadline.
pub fn admit_before(
    keys: &[String],
    repo: Option<&Path>,
    override_reason: Option<&str>,
    presented: &BTreeMap<String, u64>,
    deadline: Instant,
) -> Result<bool, Refusal> {
    if keys.is_empty() {
        return Ok(false);
    }
    let Some(fetch) = from_env(deadline) else {
        eprintln!("lane guard: local-only (PG_URL unset)");
        return Ok(false);
    };
    let own = repo.and_then(|repo| current_branch(repo, deadline));
    let override_requested = override_reason.is_some_and(|reason| !reason.trim().is_empty());
    match lanes(&fetch, keys, own.as_deref(), override_requested, presented) {
        Err(refusal) if override_requested && refusal.code == "lane_collision" => {
            eprintln!("lane guard: overridden {}", refusal.message);
            Ok(true)
        }
        result => result.map(|()| false),
    }
}

/// Only the branch checked out in the launch repository is the writer's own lane.
pub(crate) fn current_branch(repo: &Path, deadline: Instant) -> Option<String> {
    let output = host_command::capture_before(
        Command::new("git").arg("-C").arg(repo).args([
            "symbolic-ref",
            "--quiet",
            "--short",
            "HEAD",
        ]),
        Duration::from_secs(60),
        Some(deadline),
    )
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Refuse every remotely held key in one answer, or an unknown Keeper answer, before admitting
/// the request. A known collision answers for itself; an override needs every key to answer.
fn lanes(
    fetch: &Fetch,
    keys: &[String],
    own: Option<&str>,
    verify_all: bool,
    presented: &BTreeMap<String, u64>,
) -> Result<(), Refusal> {
    let mut held = Vec::new();
    for key in keys {
        let answer = fetch(key).and_then(|show| {
            let claim = claim_lane(key, &show, presented);
            lanes_of(key, &show).map(|remote| (remote, claim))
        });
        let (remote, claim) = match answer {
            Ok(answer) => answer,
            Err(error) => {
                if !verify_all {
                    refuse_held(keys, &held)?;
                }
                return Err(Refusal {
                    code: "keeper_lanes_unknown",
                    message: format!("keeper_lanes_unknown: {key}: {error}"),
                });
            }
        };
        held.extend(remote.into_iter().filter(|lane| {
            let name = lane.name.strip_prefix("refs/heads/").unwrap_or(&lane.name);
            own != Some(name)
        }));
        // The claim comes after the branches: a key is named once, by the first that holds it.
        held.extend(claim);
    }
    refuse_held(keys, &held)
}

/// The configured Keeper login of this process.
struct Login {
    url: OsString,
    token_file: Option<OsString>,
}

impl Login {
    /// An unset PG_URL selects local-only admission.
    fn from_env() -> Option<Self> {
        Some(Self {
            url: std::env::var_os("PG_URL")?,
            token_file: std::env::var_os("PG_TOKEN_FILE"),
        })
    }

    /// The URL and token file; incomplete configuration is an unknown answer.
    fn parts(&self) -> Result<(&str, &OsStr), String> {
        let url = self.url.to_str().filter(|url| !url.is_empty());
        let token_file = self.token_file.as_deref();
        Ok((
            url.ok_or("invalid PG_URL")?,
            token_file.ok_or("PG_TOKEN_FILE is required")?,
        ))
    }
}

/// Reads of `show` within one admission.
fn from_env(deadline: Instant) -> Option<Fetch> {
    let login = Login::from_env()?;
    // Leave time for local admission and process overhead within the caller's 60-second limit.
    let deadline = deadline.min(Instant::now() + Duration::from_secs(45));
    Some(Box::new(move |key| {
        let (url, token_file) = login.parts()?;
        show(
            url,
            token_file,
            key,
            deadline.min(Instant::now() + Duration::from_secs(15)),
        )
    }))
}

/// The claim requests of this process's login; `None` is local-only (PG_URL unset).
pub fn login(run_id: &str) -> Option<Call> {
    let login = Login::from_env()?;
    let run_id = run_id.to_owned();
    Some(Arc::new(move |verb| {
        let (url, token_file) = login.parts()?;
        let timeout = Instant::now() + Duration::from_secs(15);
        match verb {
            Verb::Show(key) => show(url, token_file, key, timeout),
            Verb::Claim(key) => post(
                url,
                token_file,
                "claim",
                &json!({"key":key,"run_id":run_id}),
                timeout,
            ),
            Verb::Release(key, epoch) => post(
                url,
                token_file,
                "release",
                &json!({"key":key,"epoch":epoch,"run_id":run_id}),
                timeout,
            ),
        }
    }))
}

/// Renew inherited fleet claims using their original run ID and exact epochs.
#[cfg(target_os = "linux")]
pub(crate) fn renew_existing(run_id: &str, epochs: &BTreeMap<String, u64>) -> Result<(), String> {
    let login = Login::from_env().ok_or("PG_URL is required to renew fleet claims")?;
    let (url, token_file) = login.parts()?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let claims: Vec<_> = epochs
        .iter()
        .map(|(key, epoch)| json!({"key":key,"epoch":epoch}))
        .collect();
    for chunk in claims.chunks(200) {
        let reply = post(
            url,
            token_file,
            "heartbeat_batch",
            &json!({"claims":chunk,"run_id":run_id}),
            deadline,
        )?;
        let rows = reply["results"]
            .as_array()
            .filter(|rows| rows.len() == chunk.len())
            .ok_or("Keeper did not confirm the fleet claim roster")?;
        for (expected, row) in chunk.iter().zip(rows) {
            if row["key"] != expected["key"]
                || row["epoch"] != expected["epoch"]
                || row.get("error").is_some()
                || !row["lease_until"]
                    .as_str()
                    .and_then(|until| chrono::DateTime::parse_from_rfc3339(until).ok())
                    .is_some_and(|until| until > chrono::Utc::now())
            {
                return Err(format!(
                    "Keeper did not renew the inherited claim on {}",
                    expected["key"]
                ));
            }
        }
    }
    Ok(())
}

/// Invoke the Keeper client that carries the launch's run ID in its write body.
pub fn lease_cli(run_id: &str) -> Command {
    let mut command = Command::new("plangraph");
    command
        .args(["keeper-policy", "client", "--"])
        .env("PG_CLAIM_RUN_ID", run_id);
    if let Some(python) =
        std::env::var_os("PG_KEEPER_PYTHON").or_else(|| std::env::var_os("PG_SPAWND_PYTHON"))
    {
        command.env("PG_KEEPER_PYTHON", python);
    }
    command
}

/// Read current claim identities and item update timestamps from the Keeper snapshot.
#[cfg(target_os = "linux")]
pub fn claim_snapshot(deadline: Instant) -> Result<Value, String> {
    let login = Login::from_env().ok_or("PG_URL is required for claim admission")?;
    let (url, token_file) = login.parts()?;
    let target = format!("{}/v1/snapshot", url.trim_end_matches('/'));
    let args = [
        "--fail",
        "--get",
        "--data-urlencode",
        "open=1",
        "--data-urlencode",
        "blocks=items",
        "--data-urlencode",
        "fields=key,state,epoch,claimed_by,lease_until,updated_at",
        "--data-urlencode",
        "fmt=json",
        "--",
        &target,
    ];
    request(
        Command::new("curl"),
        token_file,
        &args,
        "the claim snapshot",
        deadline.min(Instant::now() + Duration::from_secs(15)),
    )
}

/// Read the existing show endpoint.
fn show(url: &str, token_file: &OsStr, key: &str, deadline: Instant) -> Result<Value, String> {
    show_with(
        Command::new("curl"),
        url,
        token_file,
        key,
        deadline,
        "--fail",
    )
}

/// Read a claim from Keeper itself, without the CLI's offline snapshot fallback.
#[cfg(target_os = "linux")]
pub fn live_claim(key: &str, tools: &str) -> Result<Value, String> {
    let login = Login::from_env().ok_or("PG_URL is required to confirm a claim")?;
    let (url, token_file) = login.parts()?;
    let mut curl = Command::new("curl");
    curl.env("PATH", tools);
    show_with(
        curl,
        url,
        token_file,
        key,
        Instant::now() + Duration::from_secs(15),
        "--fail-with-body",
    )
}

fn show_with(
    curl: Command,
    url: &str,
    token_file: &OsStr,
    key: &str,
    deadline: Instant,
    failure_mode: &str,
) -> Result<Value, String> {
    let key_field = format!("key={key}");
    let target = format!("{}/v1/show", url.trim_end_matches('/'));
    let args = [
        failure_mode,
        "--get",
        "--data-urlencode",
        &key_field,
        "--data-urlencode",
        "fmt=json",
        "--",
        &target,
    ];
    request(curl, token_file, &args, key, deadline)
}

/// Send one claim write. A refusal is a JSON answer too (`error`, `msg`), so the HTTP status
/// does not fail the request.
fn post(
    url: &str,
    token_file: &OsStr,
    verb: &str,
    body: &Value,
    deadline: Instant,
) -> Result<Value, String> {
    let body_text = body.to_string();
    let target = format!("{}/v1/{verb}?fmt=json", url.trim_end_matches('/'));
    let args = [
        "--header",
        "Content-Type: application/json",
        "--data-raw",
        &body_text,
        "--",
        &target,
    ];
    let key = body["key"].as_str().unwrap_or_default();
    request(Command::new("curl"), token_file, &args, key, deadline)
}

/// Run one curl request with the authorization header carried on stdin.
fn request(
    mut command: Command,
    token_file: &OsStr,
    args: &[&str],
    key: &str,
    deadline: Instant,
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
    let mut stdin = tempfile::tempfile().map_err(|_| "keeper request failed")?;
    writeln!(stdin, "header = \"Authorization: Bearer {token}\"")
        .and_then(|()| stdin.rewind())
        .map_err(|_| "keeper request failed")?;
    let timeout = deadline.saturating_duration_since(Instant::now());
    if timeout < Duration::from_millis(1) {
        return Err(format!("keeper request timed out for {key}"));
    }
    command
        .args([
            "-q",
            "--silent",
            "--max-time",
            &format!("{:.3}", timeout.as_secs_f64()),
            "--proto",
            "=http,https",
            "--globoff",
            "--config",
            "-",
        ])
        .args(args)
        .stdin(stdin);
    let out = host_command::capture_until(
        &mut command,
        Some((deadline, deadline)),
        &mut false,
        false,
        Ok,
    )
    .map_err(|error| format!("keeper request for {key}: {error}"))?;
    if out.status.code() == Some(28) {
        return Err(format!("keeper request timed out for {key}"));
    }
    let answer = serde_json::from_slice::<Value>(&out.stdout);
    let missing = out.status.code() == Some(22)
        && answer.as_ref().is_ok_and(|row| row["error"] == "not_found");
    if !(out.status.success() || missing) {
        return Err(format!("keeper unreachable for {key}"));
    }
    answer.map_err(|_| "keeper returned invalid JSON".into())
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
        let error = lanes(&fetch, &keys, None, true, &BTreeMap::new()).unwrap_err();
        assert_eq!(error.code, "keeper_lanes_unknown");
        assert!(error.message.contains("fixture:SECOND"));
    }

    #[test]
    fn keeper_collision_names_every_held_key() {
        let fetch: Fetch =
            Box::new(|key| Ok(json!({"work_exists":{"lanes":[format!("lane/{key}")]}})));
        let keys = ["fixture:FIRST".into(), "fixture:SECOND".into()];
        for verify_all in [false, true] {
            let error = lanes(&fetch, &keys, None, verify_all, &BTreeMap::new()).unwrap_err();
            assert_eq!(error.code, "lane_collision");
            assert_eq!(error.message.matches("lane_collision").count(), 1);
            assert!(error.message.contains("live lane lane/fixture:FIRST"));
            assert!(error.message.contains("live lane lane/fixture:SECOND"));
        }
    }
}
