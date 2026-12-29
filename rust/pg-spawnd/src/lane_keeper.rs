//! The Keeper side of the lane guard: the open lanes of an item (the branches the Keeper host
//! sees for a key, which another host may have pushed before this checkout fetched them), the
//! claim that holds it, and the claim requests of `lane_claim`.

use crate::{
    lane_claim::{holder, leased, Call, Verb},
    lane_guard::{refuse_held, Lane, Refusal},
};
use pg_worker_core::feeder::lane::{self, ItemMatch};
use pg_worker_core::host_command;
use serde_json::{json, Value};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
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

/// Read exact Keeper keys only when a feeder branch can name two different items.
pub(crate) struct LaneKeys<'a> {
    requested: &'a [String],
    observed: OnceCell<Option<BTreeSet<String>>>,
    deadline: Option<Instant>,
}

impl<'a> LaneKeys<'a> {
    /// Keep the name lookup inside the admission's existing time limit.
    pub(crate) fn new(requested: &'a [String], deadline: Option<Instant>) -> Self {
        Self {
            requested,
            observed: OnceCell::new(),
            deadline,
        }
    }

    /// An unavailable inventory leaves a possible collision held for safety.
    pub(crate) fn matches(&self, slug: &str, key: &str) -> bool {
        match lane::match_item(slug, key) {
            Some(ItemMatch::Exact) => true,
            Some(ItemMatch::Pick(full)) => {
                let exact = lane::qualified_key(key, full);
                !self
                    .requested
                    .iter()
                    .any(|key| key.eq_ignore_ascii_case(&exact))
                    && !self
                        .observed
                        .get_or_init(|| known_keys(self.deadline))
                        .as_ref()
                        .is_some_and(|keys| keys.contains(&exact.to_ascii_lowercase()))
            }
            None => false,
        }
    }
}

/// Use the Keeper's key-only projection to disambiguate a legacy feeder lane.
fn known_keys(deadline: Option<Instant>) -> Option<BTreeSet<String>> {
    let deadline = deadline.unwrap_or_else(|| Instant::now() + Duration::from_secs(15));
    let snapshot = snapshot(deadline, false, Some("fields=key")).ok()?;
    snapshot["items"]
        .as_array()?
        .iter()
        .map(|row| row["key"].as_str().map(str::to_ascii_lowercase))
        .collect()
}

/// The open lanes of `show`'s `work_exists.lanes`; any malformed value leaves the key unknown.
fn lanes_of(key: &str, show: &Value, items: &LaneKeys<'_>) -> Result<Vec<Lane>, String> {
    let lanes = &show["work_exists"]["lanes"];
    let Some(names) = lanes.as_array() else {
        return Err(format!("keeper lanes of {key} unknown"));
    };
    names
        .iter()
        .filter_map(|value| {
            let Some(name) = value
                .as_str()
                .filter(|name| !name.trim().is_empty() && !name.chars().any(char::is_control))
            else {
                return Some(Err(format!("keeper returned an invalid lane for {key}")));
            };
            if lane::feeder_slug(name).is_some_and(|slug| !items.matches(slug, key)) {
                return None;
            }
            Some(Ok(Lane {
                name: name.to_owned(),
                keys: vec![key.to_owned()],
                source: "keeper",
            }))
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
    match lanes(
        &fetch,
        &LaneKeys::new(keys, deadline),
        own.as_deref(),
        override_requested,
        presented,
    ) {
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
    items: &LaneKeys<'_>,
    own: Option<&str>,
    verify_all: bool,
    presented: &BTreeMap<String, u64>,
) -> Result<(), Refusal> {
    let keys = items.requested;
    let mut held = Vec::new();
    for key in keys {
        let answer = fetch(key).and_then(|show| {
            let claim = claim_lane(key, &show, presented);
            lanes_of(key, &show, items).map(|remote| (remote, claim))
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

/// Read claim identities, with full item rows when verifying a feeder pick.
#[cfg(target_os = "linux")]
pub fn claim_snapshot(deadline: Instant, pick_inputs: bool) -> Result<Value, String> {
    snapshot(
        deadline,
        !pick_inputs,
        (!pick_inputs).then_some("fields=key,state,epoch,claimed_by,lease_until,updated_at"),
    )
}

/// Read the authenticated inventory with the fields needed by the caller.
fn snapshot(deadline: Instant, open_only: bool, fields: Option<&str>) -> Result<Value, String> {
    let login = Login::from_env().ok_or("PG_URL is required for claim admission")?;
    let (url, token_file) = login.parts()?;
    let target = format!("{}/v1/snapshot", url.trim_end_matches('/'));
    let mut args = vec!["--fail", "--get"];
    if open_only {
        args.extend(["--data-urlencode", "open=1"]);
    }
    args.extend([
        "--data-urlencode",
        "blocks=items",
        "--data-urlencode",
        "fmt=json",
    ]);
    if let Some(fields) = fields {
        args.extend(["--data-urlencode", fields]);
    }
    args.extend(["--", &target]);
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

/// Send a budget operation with the same Keeper login used for the placed claim.
#[cfg(target_os = "linux")]
pub struct StartBudget;

#[cfg(target_os = "linux")]
impl pg_worker_core::feeder::budget::Transport for StartBudget {
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        self.call_before(verb, body, None)
    }

    fn call_before(
        &self,
        verb: &str,
        body: Option<Value>,
        end: Option<Instant>,
    ) -> Result<Value, String> {
        let login = Login::from_env().ok_or("PG_URL is required for start budget")?;
        let (url, token_file) = login.parts()?;
        let body = body.ok_or("missing start budget operation")?.to_string();
        let target = format!("{}/v1/{verb}", url.trim_end_matches('/'));
        let args = [
            "--header",
            "Content-Type: application/json",
            "--data-raw",
            &body,
            "--",
            &target,
        ];
        let limit = Duration::from_secs(15);
        let timeout = end.map_or(limit, |end| {
            limit.min(end.saturating_duration_since(Instant::now()))
        });
        let reply = request(
            Command::new("curl"),
            token_file,
            &args,
            "the start budget",
            timeout,
            true,
        )?;
        if let Some(reason) = reply["error"].as_str() {
            return Err(format!("item_refused:{reason}"));
        }
        Ok(reply)
    }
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
        Duration::from_secs(15),
        ShowMode::LiveClaim,
    )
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

    /// A Keeper branch can name the selected item or a different item with the full slug.
    #[test]
    fn keeper_feeder_lanes_prefer_the_full_item_key() {
        let key = "fixture:AAA-1";
        let full = "fixture:AAA-1-DEADBEEF";
        let rows = json!({"work_exists":{"lanes":[
            "lane/feeder-aaa-1",
            "origin/lane/feeder-aaa-1-deadbeef",
            "lane/feeder-aaa-10",
            "lane/feeder-aaa-1-ABCDEF01",
        ]}});
        let keys = LaneKeys {
            requested: &[],
            observed: OnceCell::from(Some(BTreeSet::from([full.to_ascii_lowercase()]))),
            deadline: None,
        };
        let own = lanes_of(key, &rows, &keys).unwrap();
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].name, "lane/feeder-aaa-1");
        let other = lanes_of(full, &rows, &keys).unwrap();
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].name, "origin/lane/feeder-aaa-1-deadbeef");
    }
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
        let error = lanes(
            &fetch,
            &LaneKeys::new(&keys, None),
            None,
            true,
            &BTreeMap::new(),
        )
        .unwrap_err();
        assert_eq!(error.code, "keeper_lanes_unknown");
        assert!(error.message.contains("fixture:SECOND"));
    }

    #[test]
    fn keeper_collision_names_every_held_key() {
        let fetch: Fetch =
            Box::new(|key| Ok(json!({"work_exists":{"lanes":[format!("lane/{key}")]}})));
        let keys = ["fixture:FIRST".into(), "fixture:SECOND".into()];
        for verify_all in [false, true] {
            let error = lanes(
                &fetch,
                &LaneKeys::new(&keys, None),
                None,
                verify_all,
                &BTreeMap::new(),
            )
            .unwrap_err();
            assert_eq!(error.code, "lane_collision");
            assert_eq!(error.message.matches("lane_collision").count(), 1);
            assert!(error.message.contains("live lane lane/fixture:FIRST"));
            assert!(error.message.contains("live lane lane/fixture:SECOND"));
        }
    }
}
