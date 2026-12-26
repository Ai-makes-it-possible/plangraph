#[cfg(test)]
use super::deadline::release_until;
use super::deadline::{deadlines, request_limit, source_deadline, work_deadline, DEADLINE};
use super::*;
use pg_worker_core::host_command::capture_until;
use std::fs;
use std::io::{self, Seek, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn command_error(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::TimedOut {
        DEADLINE.into()
    } else {
        e.to_string()
    }
}
fn capture_output(cmd: &mut Command, end: Option<Instant>) -> Result<std::process::Output, String> {
    capture_until(cmd, end.map(|end| (end, end)), &mut false, false, Ok).map_err(command_error)
}

/// Bound receipt recovery by both the listing cap and the original launch deadline.
fn listing_deadline(now: Instant) -> Option<Instant> {
    let cap = now + Duration::from_secs(20);
    let end = deadlines().map_or(now + Duration::from_secs(5), |d| d.launch.min(cap));
    (now < end).then_some(end)
}

pub type Env = BTreeMap<String, String>;
/// Run the selected checkout's Python adapter with the configured interpreter.
pub(super) fn python(env: &Env, repo: &Path) -> Command {
    let executable = env
        .get("PLANGRAPH_PYTHON")
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("python3");
    let mut cmd = Command::new(executable);
    cmd.current_dir(repo).envs(env);
    if let Some(path) = module_path(env, repo) {
        cmd.env("PYTHONPATH", path);
    }
    cmd
}
/// The adapter revision of this checkout, not an unrelated editable installation, with the
/// caller's own module paths after it; `None` for a checkout without the sources.
pub(super) fn module_path(env: &Env, repo: &Path) -> Option<std::ffi::OsString> {
    if !repo.join("src/plangraph").is_dir() {
        return None;
    }
    let mut paths = vec![repo.join("src")];
    if let Some(extra) = env.get("PYTHONPATH") {
        paths.extend(std::env::split_paths(extra));
    }
    Some(std::env::join_paths(paths).unwrap_or_else(|_| repo.join("src").into_os_string()))
}
/// Construct the spawner's read-only run listing command.
pub(super) fn spawner_listing(env: &Env, repo: &Path) -> Command {
    let mut command = python(env, repo);
    command.args(["-m", "plangraph.spawner.cli", "ps"]);
    command
}

pub(super) fn output(mut cmd: Command) -> Result<Value, String> {
    output_before(&mut cmd, source_deadline())
}

/// Read and decode an adapter reply using the caller's deadline.
fn output_before(cmd: &mut Command, deadline: Option<Instant>) -> Result<Value, String> {
    cmd.stdin(Stdio::null()).env("PYTHONDONTWRITEBYTECODE", "1");
    let out = capture_output(cmd, deadline)?;
    if !out.status.success() {
        return Err(format!("adapter returned failure ({})", out.status));
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "adapter returned invalid JSON".into())
}
pub(super) fn quota_snapshots(env: &Env, repo: &Path) -> Result<Value, String> {
    output(snapshot_rows(env, repo, "id"))
}
/// The same read-only source with every stored row, oldest id first, for readers that pick
/// the newest observation themselves.
pub(super) fn quota_snapshot_history(env: &Env, repo: &Path) -> Result<Value, String> {
    output(snapshot_rows(env, repo, "all"))
}

/// Publish history under an export-specific cap. The pool keeps its caller's deadline.
pub(crate) fn quota_export_history(env: &Env, repo: &Path) -> Result<Value, String> {
    output_within(snapshot_rows(env, repo, "all"), EXPORT_CAP)
}
/// The publisher's rows, under the same cap: a standalone command has no caller deadline.
pub(super) fn quota_export_snapshots(env: &Env, repo: &Path) -> Result<Value, String> {
    output_within(snapshot_rows(env, repo, "id"), EXPORT_CAP)
}
const EXPORT_CAP: Duration = Duration::from_secs(20);

/// Read an adapter reply under its own cap, inside the caller's deadline.
pub(super) fn output_within(mut cmd: Command, cap: Duration) -> Result<Value, String> {
    let cap = Instant::now() + cap;
    let deadline = source_deadline().map_or(cap, |end| end.min(cap));
    output_before(&mut cmd, Some(deadline))
}

/// Keeper items in review that no live review run of the spawner listing holds.
pub(crate) fn waiting_reviews(env: &Env, repo: &Path, snapshot: &Value) -> Result<usize, String> {
    if !snapshot["items"].is_array() {
        return Err("keeper snapshot has no items".into());
    }
    let listing = output_within(spawner_listing(env, repo), Duration::from_secs(60))?;
    waiting_in(snapshot, listing)
}

/// The count of one listing. A listing that misses a host's runs gives none, and a stale row is a
/// dead process that holds no review.
fn waiting_in(snapshot: &Value, mut listing: Value) -> Result<usize, String> {
    if let Some(rows) = listing.get_mut("runs").and_then(Value::as_array_mut) {
        if rows.iter().any(|row| row["status"] == "unknown") {
            return Err("a host did not list all of its runs".into());
        }
        rows.retain(|row| row["stale"] != true);
    }
    let runs = super::sources::read_runs(&listing)?;
    Ok(super::pool::ready_reviews(snapshot, &runs))
}

/// Construct the existing read-only quota adapter for the requested projection.
fn snapshot_rows(env: &Env, repo: &Path, latest: &str) -> Command {
    let mut cmd = python(env, repo);
    cmd.args(["-c", "import json, sys; from plangraph.routing_support.quota_snapshots import fetch_snapshot_rows; print(json.dumps(fetch_snapshot_rows(latest=sys.argv[1])))", latest]);
    cmd
}
pub trait Transport {
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String>;
    fn call_before(
        &self,
        verb: &str,
        body: Option<Value>,
        _end: Option<Instant>,
    ) -> Result<Value, String> {
        self.call(verb, body)
    }
    /// `call_before`, saying also whether a failed request had left this host. A transport
    /// that cannot tell reports it as sent.
    fn send(
        &self,
        verb: &str,
        body: Option<Value>,
        end: Option<Instant>,
    ) -> Result<Value, CallError> {
        self.call_before(verb, body, end)
            .map_err(|error| CallError {
                sent: true,
                fault: false,
                error,
            })
    }
    /// The login that claims, when it is not the one that reads.
    fn claimant(&self) -> Option<&dyn Transport> {
        None
    }
}
/// A request that got no usable reply.
pub struct CallError {
    pub sent: bool,
    /// An unsent request that a definite local fault stopped, not a deadline or the network.
    pub fault: bool,
    pub error: String,
}
pub(super) fn release_claim(keeper: &impl Transport, key: &str, epoch: u64) -> Result<(), String> {
    release_before(keeper, key, epoch, source_deadline())
}
fn release_before(
    keeper: &impl Transport,
    key: &str,
    epoch: u64,
    end: Option<Instant>,
) -> Result<(), String> {
    keeper
        .call_before(
            "release?fmt=json",
            Some(json!({"key":key,"epoch":epoch})),
            end,
        )
        .map(|_| ())
}
pub(super) struct Keeper<'a> {
    pub env: &'a Env,
}
/// Names the token file of the login that claims and reserves on a live computer. That login is
/// limited to its project; the attempt history needs a login that sees every project.
pub(super) const CLAIM_TOKEN: &str = "PG_FEEDER_TOKEN_FILE";
/// The environment of the claiming login; without one of its own, the reading login claims.
pub(super) fn claim_env(env: &Env) -> Env {
    let mut claiming = env.clone();
    if let Some(path) = env.get(CLAIM_TOKEN).filter(|path| !path.is_empty()) {
        claiming.insert("PG_TOKEN_FILE".into(), path.clone());
    }
    claiming
}
/// The feeder's two logins: claims and reservations go to `claims`, every other read to `reads`.
pub(super) struct Logins<'a> {
    reads: Keeper<'a>,
    claims: Keeper<'a>,
}
impl<'a> Logins<'a> {
    pub(super) fn new(env: &'a Env, claiming: &'a Env) -> Self {
        Self {
            reads: Keeper { env },
            claims: Keeper { env: claiming },
        }
    }
    fn of(&self, verb: &str) -> &Keeper<'a> {
        let reserves = ["claim?", "release?", "feeder_backoff"]
            .iter()
            .any(|prefix| verb.starts_with(prefix));
        if reserves {
            &self.claims
        } else {
            &self.reads
        }
    }
}
impl Transport for Logins<'_> {
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        self.of(verb).call(verb, body)
    }
    fn call_before(
        &self,
        verb: &str,
        body: Option<Value>,
        end: Option<Instant>,
    ) -> Result<Value, String> {
        self.of(verb).call_before(verb, body, end)
    }
    fn send(
        &self,
        verb: &str,
        body: Option<Value>,
        end: Option<Instant>,
    ) -> Result<Value, CallError> {
        self.of(verb).send(verb, body, end)
    }
    fn claimant(&self) -> Option<&dyn Transport> {
        Some(&self.claims)
    }
}
/// The same keeper transport with a caller-chosen request limit, for verbs that read git.
pub struct SlowKeeper<'a> {
    pub env: &'a Env,
    pub max_time_secs: u32,
}
pub(crate) const KEEPER_TIMEOUT: &str = "keeper request timed out (curl_exit=28)";
const KEEPER_CALL_SECONDS: u32 = 20;
mod http;
use http::http_response;
pub use http::{MERGE_INDEX_EXPIRED, MERGE_INDEX_RUNNING};
impl Transport for Keeper<'_> {
    /// Discovery uses the policy cutoff. Admitted work supplies its own bound via call_before.
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        self.call_before(verb, body, work_deadline())
    }
    fn call_before(
        &self,
        verb: &str,
        body: Option<Value>,
        end: Option<Instant>,
    ) -> Result<Value, String> {
        self.send(verb, body, end).map_err(|call| call.error)
    }
    fn send(
        &self,
        verb: &str,
        body: Option<Value>,
        end: Option<Instant>,
    ) -> Result<Value, CallError> {
        post(self.env, verb, body, KEEPER_CALL_SECONDS, end)
    }
}
impl Transport for SlowKeeper<'_> {
    /// Use the configured per-request limit for calls without a caller deadline.
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        self.call_before(verb, body, None)
    }

    /// Bound a slow-capable request to the caller's remaining time when supplied.
    fn call_before(
        &self,
        verb: &str,
        body: Option<Value>,
        end: Option<Instant>,
    ) -> Result<Value, String> {
        post(self.env, verb, body, self.max_time_secs, end).map_err(|call| call.error)
    }
}
/// curl ends with these before it has a connection to send the request on.
const CURL_NOT_CONNECTED: [i32; 5] = [5, 6, 7, 35, 60];
/// curl ends with these on a URL it cannot use.
const CURL_BAD_URL: [i32; 2] = [1, 3];

fn post(
    env: &Env,
    verb: &str,
    body: Option<Value>,
    max_time_secs: u32,
    end: Option<Instant>,
) -> Result<Value, CallError> {
    let mut started = false;
    let out =
        run_curl(env, verb, body, max_time_secs, end, &mut started).map_err(|error| CallError {
            sent: started,
            fault: !started && error != DEADLINE,
            error,
        })?;
    let failed = |sent, fault, error| Err(CallError { sent, fault, error });
    match out.status.code() {
        Some(0) => http_response(&out.stdout, verb).or_else(|error| failed(true, false, error)),
        Some(28) => failed(true, false, KEEPER_TIMEOUT.into()),
        Some(code) => {
            let bad_url = CURL_BAD_URL.contains(&code);
            failed(
                !bad_url && !CURL_NOT_CONNECTED.contains(&code),
                bad_url,
                format!("keeper request failed: curl_exit={code}"),
            )
        }
        None => failed(
            true,
            false,
            format!("keeper request failed: curl {status}", status = out.status),
        ),
    }
}

/// Run one request; `started` says whether curl ran at all.
fn run_curl(
    env: &Env,
    verb: &str,
    body: Option<Value>,
    max_time_secs: u32,
    end: Option<Instant>,
    started: &mut bool,
) -> Result<std::process::Output, String> {
    let now = Instant::now();
    let max_time_secs = match end {
        Some(end) => request_limit(end, now, max_time_secs).ok_or(DEADLINE)?,
        None => max_time_secs,
    };
    let url = env.get("PG_URL").ok_or("PG_URL missing")?;
    let path = env.get("PG_TOKEN_FILE").ok_or("PG_TOKEN_FILE missing")?;
    let token = fs::read_to_string(path).map_err(|_| "keeper token file unreadable")?;
    let token = token.trim();
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.=+/".contains(&b))
    {
        return Err("invalid keeper token".into());
    }
    let config = format!("header = \"Authorization: Bearer {token}\"\n");
    let mut input = tempfile::tempfile().map_err(|_| "keeper request failed")?;
    input
        .write_all(config.as_bytes())
        .and_then(|_| input.rewind())
        .map_err(|_| "keeper request failed")?;
    let mut cmd = Command::new("curl");
    cmd.envs(env);
    cmd.args([
        "--disable",
        "--silent",
        "--max-time",
        &max_time_secs.to_string(),
        "--proto",
        "=http,https",
        "--config",
        "-",
        "--write-out",
        "\n%{http_code}\n%{content_type}\n%{size_download}",
    ])
    .arg(format!("{}/v1/{verb}", url.trim_end_matches('/')))
    .stdin(input);
    if let Some(body) = body {
        cmd.args([
            "--header",
            "Content-Type: application/json",
            "--data",
            &body.to_string(),
        ]);
    }
    let window = end.map(|end| (end, end));
    capture_until(&mut cmd, window, started, false, Ok).map_err(command_error)
}

mod launching;
#[cfg(test)]
use launching::pin_local;
pub(super) use launching::Adapters;

#[cfg(test)]
mod tests;
