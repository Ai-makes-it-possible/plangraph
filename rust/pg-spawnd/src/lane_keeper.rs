//! The Keeper side of the lane guard: the open lanes of an item (the branches the Keeper host
//! sees for a key, which another host may have pushed before this checkout fetched them), the
//! claim that holds it, and the claim requests of `lane_claim`.

use crate::{
    lane_claim::{check_claim_binding, holder, leased, Call, Verb},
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
    process::{Command, Stdio},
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
fn claim_lane(
    key: &str,
    show: &Value,
    presented: &BTreeMap<String, u64>,
) -> Result<Option<Lane>, String> {
    if presented.contains_key(key) {
        // Admission has no launch record yet. Run-bound epochs require a known run.
        check_claim_binding(show, None)?;
    }
    let epoch = show["epoch"].as_u64();
    let own = epoch.is_some() && presented.get(key).copied() == epoch && leased(show);
    Ok((show["state"] == "claimed" && !own).then(|| Lane {
        name: holder(show),
        keys: vec![key.to_owned()],
        source: "keeper",
    }))
}

/// Confirm every key against Keeper and return whether an override was needed. `presented` are
/// the claim epochs the launcher holds.
pub fn admit(
    keys: &[String],
    repo: Option<&Path>,
    override_reason: Option<&str>,
    presented: &BTreeMap<String, u64>,
) -> Result<bool, Refusal> {
    admit_before(keys, repo, override_reason, presented, None)
}

/// Read branch and Keeper state without spending time beyond the launch deadline.
pub fn admit_before(
    keys: &[String],
    repo: Option<&Path>,
    override_reason: Option<&str>,
    presented: &BTreeMap<String, u64>,
    deadline: Option<Instant>,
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
pub(crate) fn current_branch(repo: &Path, deadline: Option<Instant>) -> Option<String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(["symbolic-ref", "--quiet", "--short", "HEAD"]);
    let output =
        host_command::capture_before(&mut command, crate::lane_branches::GIT_LIMIT, deadline)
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
            let claim = claim_lane(key, &show, presented)?;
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
fn from_env(deadline: Option<Instant>) -> Option<Fetch> {
    let login = Login::from_env()?;
    let bounded = deadline.is_some();
    // Leave time for local admission and process overhead within the caller's 60-second limit.
    let local = Instant::now() + Duration::from_secs(45);
    let deadline = deadline.map_or(local, |deadline| deadline.min(local));
    Some(Box::new(move |key| {
        let (url, token_file) = login.parts()?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining < Duration::from_millis(1) {
            return Err("keeper lane admission deadline reached".into());
        }
        show(
            url,
            token_file,
            key,
            remaining.min(Duration::from_secs(15)),
            bounded,
        )
    }))
}

/// The claim requests of this process's login; `None` is local-only (PG_URL unset).
pub fn login() -> Option<Call> {
    let login = Login::from_env()?;
    Some(Arc::new(move |verb| {
        let (url, token_file) = login.parts()?;
        let timeout = Duration::from_secs(15);
        match verb {
            Verb::Show(key) => show(url, token_file, key, timeout, false),
            Verb::Claim(key) => post(url, token_file, "claim", &json!({"key":key}), timeout),
            Verb::Release(key, epoch) => post(
                url,
                token_file,
                "release",
                &json!({"key":key,"epoch":epoch}),
                timeout,
            ),
        }
    }))
}

/// Start the native Keeper client with the original login environment and a run ID.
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

/// Curl's retry flags for the time left: none when a 2 s pause would not fit, so an unavailable
/// Keeper fails at once instead of sleeping into the deadline.
#[cfg(target_os = "linux")]
fn retry_flags(left: Duration) -> Vec<String> {
    if left < Duration::from_secs(3) {
        return Vec::new();
    }
    ["--retry", "3", "--retry-delay", "2", "--retry-max-time"]
        .into_iter()
        .map(str::to_owned)
        .chain([left.as_secs().min(15).to_string()])
        .collect()
}

#[cfg(all(test, target_os = "linux"))]
mod retry_tests {
    use super::*;

    /// A claim snapshot asks again only when the pause fits the time left, and the retry time is never 0.
    #[test]
    fn claim_snapshot_retries_only_when_the_pause_fits() {
        assert!(retry_flags(Duration::from_millis(900)).is_empty());
        assert!(retry_flags(Duration::from_millis(2900)).is_empty());
        assert_eq!(
            retry_flags(Duration::from_secs(4)),
            [
                "--retry",
                "3",
                "--retry-delay",
                "2",
                "--retry-max-time",
                "4"
            ]
        );
        assert_eq!(retry_flags(Duration::from_secs(99)).last().unwrap(), "15");
    }
}

/// Read current claim identities and item update timestamps from the Keeper snapshot.
#[cfg(target_os = "linux")]
pub fn claim_snapshot(deadline: Instant) -> Result<Value, String> {
    let login = Login::from_env().ok_or("PG_URL is required for claim admission")?;
    let (url, token_file) = login.parts()?;
    let target = format!("{}/v1/snapshot", url.trim_end_matches('/'));
    let left = deadline.saturating_duration_since(Instant::now());
    let retry = retry_flags(left);
    let mut args: Vec<&str> = vec!["--fail"];
    args.extend(retry.iter().map(String::as_str));
    args.extend([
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
    ]);
    request(
        Command::new("curl"),
        token_file,
        &args,
        "the claim snapshot",
        deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(15)),
        true,
    )
}

/// Read the existing show endpoint.
fn show(
    url: &str,
    token_file: &OsStr,
    key: &str,
    timeout: Duration,
    bounded: bool,
) -> Result<Value, String> {
    show_with(
        Command::new("curl"),
        url,
        token_file,
        key,
        timeout,
        if bounded {
            ShowMode::Bounded
        } else {
            ShowMode::Legacy
        },
    )
}

/// Read a claim directly from Keeper within the caller's deadline.
pub fn live_claim(
    key: &str,
    tools: impl AsRef<OsStr>,
    deadline: Option<Instant>,
) -> Result<Value, String> {
    let login = Login::from_env().ok_or("PG_URL is required to confirm a claim")?;
    let (url, token_file) = login.parts()?;
    let mut curl = Command::new("curl");
    curl.env("PATH", tools);
    let limit = Duration::from_secs(15);
    let timeout = deadline.map_or(limit, |end| {
        end.saturating_duration_since(Instant::now()).min(limit)
    });
    show_with(curl, url, token_file, key, timeout, ShowMode::LiveClaim)
}

enum ShowMode {
    Legacy,
    Bounded,
    LiveClaim,
}

/// Read a show response with the chosen admission transport.
fn show_with(
    curl: Command,
    url: &str,
    token_file: &OsStr,
    key: &str,
    timeout: Duration,
    mode: ShowMode,
) -> Result<Value, String> {
    let key_field = format!("key={key}");
    let target = format!("{}/v1/show", url.trim_end_matches('/'));
    let args = [
        if matches!(mode, ShowMode::LiveClaim) {
            "--fail-with-body"
        } else {
            "--fail"
        },
        "--get",
        "--data-urlencode",
        &key_field,
        "--data-urlencode",
        "fmt=json",
        "--",
        &target,
    ];
    request(
        curl,
        token_file,
        &args,
        key,
        timeout,
        !matches!(mode, ShowMode::Legacy),
    )
}

/// Send one claim write. A refusal is a JSON answer too (`error`, `msg`), so the HTTP status
/// does not fail the request.
fn post(
    url: &str,
    token_file: &OsStr,
    verb: &str,
    body: &Value,
    timeout: Duration,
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
    request(Command::new("curl"), token_file, &args, key, timeout, false)
}

/// Run one curl request with the authorization header carried on stdin.
fn request(
    mut command: Command,
    token_file: &OsStr,
    args: &[&str],
    key: &str,
    timeout: Duration,
    bounded: bool,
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
    if bounded && timeout < Duration::from_millis(1) {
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
        .args(args);
    let header = format!("header = \"Authorization: Bearer {token}\"\n");
    if !bounded {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "cannot execute curl")?;
        child
            .stdin
            .take()
            .ok_or("curl stdin unavailable")?
            .write_all(header.as_bytes())
            .map_err(|_| "keeper request failed")?;
        let out = child
            .wait_with_output()
            .map_err(|_| "keeper request failed")?;
        return if out.status.success() {
            serde_json::from_slice(&out.stdout).map_err(|_| "keeper returned invalid JSON".into())
        } else {
            Err(format!("keeper unreachable for {key}"))
        };
    }
    let deadline = Instant::now() + timeout;
    let mut stdin = tempfile::tempfile().map_err(|_| "keeper request failed")?;
    stdin
        .write_all(header.as_bytes())
        .and_then(|()| stdin.rewind())
        .map_err(|_| "keeper request failed")?;
    command.stdin(stdin);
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
