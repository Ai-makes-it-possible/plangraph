use super::deadline::{
    deadlines, release_until, request_limit, source_deadline, work_deadline, Deadlines, DEADLINE,
};
use super::{backoff, launch, live, receipts, *};
use pg_worker_core::host_command::capture_until;
use std::fs::{self, OpenOptions};
use std::io::{self, Seek, Write};
use std::path::{Path, PathBuf};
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
        return Err("adapter returned failure".into());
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
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        post(self.env, verb, body, self.max_time_secs, None).map_err(|call| call.error)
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

fn pin_local(cmd: &mut Command, dir: &Path) -> io::Result<()> {
    let path = dir.join("placement.json");
    crate::atomic::write(&path, br#"{"hosts":{},"public_repos":[]}"#)
        .map_err(|_| io::Error::other("cannot write local placement policy"))?;
    cmd.env("PLANGRAPH_OVERFLOW_HOSTS", path);
    Ok(())
}

pub(super) struct Adapters<'a, T> {
    pub keeper: T,
    pub env: &'a Env,
    pub repo: PathBuf,
    pub state: PathBuf,
    pub host: String,
    /// The limits and the record of real starts; `None` for mechanics without a setting.
    pub gate: Option<live::Gate>,
}

/// One cleanup share for settlement, so the claim releases that follow keep their time.
fn settle_deadline(claims: usize) -> Instant {
    let share = |d: Deadlines| release_until(d.hard, Instant::now(), claims as u32 + 1);
    deadlines().map_or_else(batch_call_deadline, share)
}

/// Bound an in-flight keeper call independently of the cutoff for starting batches.
fn batch_call_deadline() -> Instant {
    let cap = Instant::now() + Duration::from_secs(KEEPER_CALL_SECONDS.into());
    deadlines().map_or(cap, |d| cap.min(d.hard))
}

impl<T: Transport> Launch for Adapters<'_, T> {
    fn may_start(&mut self, runs: &[Run], policy: &Policy) -> Result<(), NoStart> {
        super::start_disk::may_start_here(self.env, &self.host, runs, policy)
    }

    /// Admit another attempt only while the tick work window is open.
    fn time_left(&self) -> bool {
        work_deadline().is_none_or(|end| Instant::now() < end)
    }
    fn claim(&mut self, key: &str) -> Result<u64, ClaimError> {
        let result = self
            .keeper
            .call_before(
                "claim?fmt=json",
                Some(json!({"key":key})),
                Some(batch_call_deadline()),
            )
            .map_err(|e| {
                if let Some(code) = e.strip_prefix("item_refused:") {
                    ClaimError::Refused(code.into())
                } else {
                    ClaimError::Unavailable(e)
                }
            })?;
        result["epoch"].as_u64().ok_or_else(|| {
            ClaimError::Unavailable("claim result missing epoch; reconcile claim".into())
        })
    }
    fn release(&mut self, key: &str, epoch: u64) -> Result<(), String> {
        self.release_pending(key, epoch, 1)
    }
    fn release_pending(&mut self, key: &str, epoch: u64, pending: u32) -> Result<(), String> {
        let end = deadlines().map(|d| release_until(d.hard, Instant::now(), pending));
        release_before(&self.keeper, key, epoch, end)
    }
    /// Check the current roster from Keeper after claim and rival reads.
    fn parked(&mut self, claims: &BTreeMap<String, u64>) -> Result<Vec<Value>, String> {
        let snapshot =
            self.keeper
                .call_before("snapshot?fmt=json", None, Some(batch_call_deadline()))?;
        let prerequisites = selection::Prerequisites::read(&snapshot)?;
        Ok(claims
            .iter()
            .flat_map(|(key, epoch)| {
                prerequisites
                    .member(key)
                    .filter(|row| row["state"] == "claimed" && row["epoch"] == *epoch)
                    .map_or_else(
                        || {
                            vec![json!({"item_key":key,"input_id":key,"owner":null,
                    "reason":"prerequisite_authority_missing"})]
                        },
                        |row| prerequisites.parked(row),
                    )
            })
            .collect())
    }
    fn reserve(&mut self, claims: &BTreeMap<String, u64>) -> Result<Vec<Value>, String> {
        let end = Some(batch_call_deadline());
        backoff::reserve(&self.keeper, &self.state, &self.host, claims, end)
    }
    fn start_hold(&mut self) -> Option<(String, bool)> {
        self.gate.as_ref().and_then(live::Gate::hold)
    }
    fn record_start(&mut self, items: &[Task], status: &str) -> Result<(), (String, bool)> {
        let written = self
            .gate
            .as_ref()
            .map_or(Ok(()), |g| g.record_start(items, status));
        if written.is_err() {
            // No writer can have the reserved status file yet.
            let _ = fs::remove_file(status);
        }
        written
    }
    fn revoked(&mut self) -> Option<(String, bool)> {
        self.gate.as_ref().and_then(|gate| gate.stopped.take())
    }
    fn record_result(&mut self, status: &str, answer: Result<&Value, &str>) -> Option<String> {
        self.gate.as_ref()?.record_result(status, answer)
    }
    fn stand_down(&mut self, claims: &BTreeMap<String, u64>, reason: &str) {
        // A held start is not a failed start of its items.
        let held = ("capacity", backoff::redacted(reason));
        let end = Some(settle_deadline(claims.len()));
        backoff::abandon(&self.keeper, &self.state, claims, held, end);
    }
    fn abandon(&mut self, claims: &BTreeMap<String, u64>, reason: &str) {
        let failed = ("failure", backoff::redacted(reason));
        let end = Some(settle_deadline(claims.len()));
        backoff::abandon(&self.keeper, &self.state, claims, failed, end);
    }
    /// Reserve a review directory and its status file exclusively for one launch.
    fn allocate_status(&mut self, wanted: &str) -> Result<String, String> {
        let path = Path::new(wanted);
        let directory = path.parent().ok_or("status directory missing")?;
        let parent = directory.parent().ok_or("review directory missing")?;
        let name = path.file_name().ok_or("status filename missing")?;
        fs::create_dir_all(parent).map_err(|_| "cannot create review directory")?;
        for n in 0..64 {
            let attempt = if n == 0 {
                directory.to_path_buf()
            } else {
                PathBuf::from(format!("{}-{n}", directory.display()))
            };
            match fs::create_dir(&attempt) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err("cannot create review directory".into()),
            }
            let candidate = attempt.join(name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(_) => return Ok(candidate.to_string_lossy().into_owned()),
                Err(_) => return Err("cannot create status file".into()),
            }
        }
        Err("no free status file name".into())
    }
    fn rival(
        &mut self,
        key: &str,
        files: &[String],
        batch: &[String],
    ) -> Result<Option<String>, String> {
        if files.is_empty() {
            return Ok(None);
        }
        let snapshot =
            self.keeper
                .call_before("snapshot?fmt=json", None, Some(batch_call_deadline()))?;
        let now = chrono::Utc::now();
        let others = snapshot["items"]
            .as_array()
            .ok_or("snapshot missing items")?;
        for other in others {
            let Some(name) = other["key"].as_str() else {
                continue;
            };
            let lapsed = other["lease_until"]
                .as_str()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .is_some_and(|at| at < now);
            let project = |k: &str| k.split_once(':').map(|(p, _)| p.to_owned());
            if project(name) != project(key)
                || name == key
                || batch.iter().any(|k| k == name)
                || other["state"] != "claimed"
                || lapsed
            {
                continue;
            }
            // A claim whose scope cannot be read is a rival: unknown files may overlap.
            let overlap = |paths: &[String]| {
                paths
                    .iter()
                    .any(|a| files.iter().any(|b| super::scope::overlaps(a, b)))
            };
            let note_conflict = decode_task(other).map_or(true, |task| overlap(&task.files));
            // A writer launched from a spec holds its entire write set, even if the keeper note predates it.
            let spec_conflict = match super::specs::write_set(&self.repo, name) {
                Ok(Some(paths)) => overlap(&paths),
                Ok(None) => false,
                Err(_) => true,
            };
            if note_conflict || spec_conflict {
                return Ok(Some(name.to_owned()));
            }
        }
        Ok(None)
    }
    fn start(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
    ) -> Result<Value, String> {
        self.start_with_ownership(card, brief, claims)
            .map_err(|(error, _)| error)
    }
    fn start_with_ownership(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
    ) -> Result<Value, (String, bool)> {
        // The reserved status file is given back only while no writer can have started: when
        // the spawner never ran here or under an earlier grant. Once it ran, a lost or malformed
        // receipt does not prove that no writer started, and a freed name could be reserved
        // again while that writer appends.
        let mut spawner_ran = false;
        // A reserved start needs its single dispatch grant before the subprocess may run.
        let status = card["writer_status_path"].as_str().unwrap_or_default();
        // The grant must arrive while a launch is still allowed.
        let cutoff = deadlines().map(|d| d.launch);
        let end = cutoff.map_or_else(batch_call_deadline, |at| batch_call_deadline().min(at));
        let result = backoff::dispatch(
            &self.keeper,
            &self.state,
            claims,
            status,
            Some(end),
            &mut spawner_ran,
        )
        .map_err(|error| {
            let late = cutoff.is_some_and(|at| Instant::now() >= at);
            if late && !receipts::refused_dispatch(&error) {
                io::ErrorKind::TimedOut.into()
            } else {
                error
            }
        })
        .and_then(|()| self.launch(card, brief, claims, &mut spawner_ran));
        if result.is_err() && !spawner_ran {
            if let Some(path) = card["writer_status_path"].as_str() {
                let _ = fs::remove_file(path);
                // No spawner ran: the hour and the token budget get the start back.
                if let Some(gate) = &self.gate {
                    gate.record_withdrawn(path);
                }
            }
        }
        match result {
            Ok(run) => {
                backoff::admitted(&self.state, claims, &run);
                Ok(run)
            }
            Err(error) => {
                let refused = receipts::definitive(&error);
                // Only a proven end settles the reservation; anything else stays unresolved.
                if refused || !spawner_ran {
                    let outcome = receipts::outcome(&error);
                    let end = Some(settle_deadline(claims.len()));
                    backoff::abandon(&self.keeper, &self.state, claims, outcome, end);
                }
                Err((command_error(error), spawner_ran && !refused))
            }
        }
    }
}
impl<T: Transport> Adapters<'_, T> {
    /// Adopt only a unique admission linked to the status file reserved for this launch.
    fn listed_admission(&self, card: &Value) -> Option<Value> {
        let status_path = card["writer_status_path"].as_str()?;
        let members = receipts::roster(&card["item_keys"], &card["item_key"])?;
        let end = listing_deadline(Instant::now())?;
        let mut command = spawner_listing(self.env, &self.repo);
        let out = capture_output(command.arg("--local").stdin(Stdio::null()), Some(end)).ok()?;
        if !out.status.success() {
            return None;
        }
        let listing: Value = serde_json::from_slice(&out.stdout).ok()?;
        let mut matching = listing["runs"].as_array()?.iter().filter(|run| {
            run["overflow_remote"] != true
                && run["origin_receipt"] != true
                && receipts::bound(run, &members, Some(status_path), None)
                && receipts::admitted(run)
        });
        let run = matching.next()?;
        matching.next().is_none().then(|| run.clone())
    }

    /// Launch within the tick's budget and keep the claim association with its admitted run.
    fn launch(
        &self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
        spawner_ran: &mut bool,
    ) -> io::Result<Value> {
        if deadlines().is_some_and(|d| Instant::now() >= d.launch) {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        let dir = tempfile::Builder::new()
            .prefix("launch-")
            .tempdir_in(&self.state)
            .map_err(|_| io::Error::other("cannot create launch directory"))?;
        let card_path = dir.path().join("card.json");
        let prompt_path = dir.path().join("brief.md");
        fs::write(&card_path, launch::launch_card(card, claims).to_string())
            .map_err(|_| io::Error::other("cannot write card"))?;
        fs::write(&prompt_path, brief).map_err(|_| io::Error::other("cannot write brief"))?;
        let mut cmd = python(self.env, &self.repo);
        pin_local(&mut cmd, dir.path())?;
        cmd.args([
            "-m",
            "plangraph.spawner.cli",
            "spawn",
            "--role",
            "implement",
            "--card",
        ])
        .arg(format!("@{}", card_path.display()))
        .arg("--prompt-file")
        .arg(prompt_path)
        .args(["--wait", "0"]);
        pg_worker_core::priority::apply(&mut cmd, pg_worker_core::priority::Class::AGENT);
        // The dispatch grant above can take long: a stop switch set meanwhile still stops the
        // start, and so do readings that have grown too old.
        if let Some(reason) = self.gate.as_ref().and_then(live::Gate::stop_before_spawn) {
            return Err(io::Error::other(receipts::NotSent(reason)));
        }
        let window = deadlines().map(|d| (d.launch, d.launch));
        let receipt = capture_until(cmd.stdin(Stdio::null()), window, spawner_ran, true, |out| {
            receipts::parse_launch(&out.stdout, out.status.code())
        });
        let mut run = match receipt {
            Ok(run) => run,
            Err(error) if *spawner_ran && !receipts::definitive(&error) => {
                self.listed_admission(card).ok_or(error)?
            }
            Err(error) => return Err(error),
        };
        if run["host"].as_str().is_none_or(str::is_empty) {
            run["host"] = json!(self.host);
        }
        if !run["started"].is_number() {
            run["started"] = json!(chrono::Utc::now().timestamp_millis() as f64 / 1000.0);
        }
        run["item_key"] = card["item_key"].clone();
        run["files"] = card["files"].clone();
        if card["item_keys"].is_array() {
            run["item_keys"] = card["item_keys"].clone();
        }
        if receipts::write_admission(&dir.path().join("receipt.json"), &run, claims).is_err() {
            run["feeder_warning"] = json!("receipt persistence failed; claim retained");
        }
        let _ = dir.keep();
        Ok(run)
    }
}

#[cfg(test)]
mod tests;
