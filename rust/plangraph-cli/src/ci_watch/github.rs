use super::github_budget as budget;
use super::logs::LOG_CAP;
use serde_json::Value;
use std::cell::Cell;
use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

pub trait Github {
    fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String>;
    /// First page only (newest first), one REST call.
    fn page(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String>;
    fn log(&mut self, job: u64) -> Result<String, String>;
    /// Read the failed steps of a pinned job if its full log exceeded the size limit.
    fn failed_log(&mut self, _run: u64, _attempt: u64, _job: u64) -> Result<String, String> {
        Err("failed step logs are not supported here".into())
    }
    fn rerun(&mut self, run: u64) -> Result<(), String>;
    fn flake_artifacts(&mut self, _run: u64) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    fn flake_archive(&mut self, _artifact: u64) -> Result<Vec<u8>, String> {
        Err("artifact downloads are not supported here".into())
    }
    /// `gh run <verb> <run>`: verb is `rerun-failed`, `rerun` or `cancel`.
    fn run_verb(&mut self, _run: u64, _verb: &str) -> Result<(), String> {
        Err("run verbs are not supported here".into())
    }
    /// One GraphQL read with string variables.
    fn graphql(&mut self, _query: &str, _variables: &[(&str, &str)]) -> Result<Value, String> {
        Err("graphql reads are not supported here".into())
    }
    /// Decode the JSON response from one REST call.
    fn value(&mut self, _endpoint: &str) -> Result<Value, String> {
        Err("single-object reads are not supported here".into())
    }
    /// Every row of a listing that states `total_count`; an answer holding fewer distinct rows is an error.
    fn inventory(&mut self, _endpoint: &str, _field: &str) -> Result<Vec<Value>, String> {
        Err("complete listings are not supported here".into())
    }
}
pub struct Gh {
    pub repo: String,
}

thread_local!(static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) });
/// Bound every later `command` of this thread by one shared deadline.
pub(crate) fn set_deadline(deadline: Instant) {
    DEADLINE.set(Some(deadline));
}
/// Run `call` under its own deadline, then restore the thread's earlier one.
pub(crate) fn bounded<T>(limit: Duration, call: impl FnOnce() -> T) -> T {
    let earlier = DEADLINE.replace(Some(Instant::now() + limit));
    let out = call();
    DEADLINE.set(earlier);
    out
}
#[cfg(test)]
pub(crate) fn deadline() -> Option<Instant> {
    DEADLINE.get()
}

/// A previewing run (`ci-watch --dry-run`) writes nothing into the request cache.
pub(crate) fn read_only() {
    budget::set_read_only();
}

/// The refusal for a `gh` command that must not be sent while the request limit is used up.
pub(crate) fn gated(command: &Command) -> Option<String> {
    budget::gate(command)
}

/// `gh api rate_limit` with the refused request's credential, inside the caller's deadline (else
/// 30 seconds): the probe never outlasts the bounded call that found the refusal.
fn probe(token: Option<&str>) -> impl FnMut(&[&str]) -> Result<Output, String> + '_ {
    move |args| {
        let mut command = Command::new("gh");
        command.args(args).stdin(Stdio::null());
        if let Some(token) = token {
            command.env_remove("GITHUB_TOKEN").env("GH_TOKEN", token);
        }
        let left = DEADLINE
            .get()
            .map_or(Duration::from_secs(30), |at| {
                at.saturating_duration_since(Instant::now())
            })
            .min(Duration::from_secs(30));
        if left.is_zero() {
            return Err("gh time limit reached".into());
        }
        pg_worker_core::host_command::capture_with_stdout_limit(&mut command, left, 1 << 20)
            .map_err(|_| "cannot execute gh".to_owned())
    }
}

/// The clear refusal when a failed GraphQL `gh` call was answered with the request limit.
pub(crate) fn limit_refusal(output: &Output) -> Option<String> {
    budget::refusal(output, true, None, &mut probe(None))
}

/// The clear refusal when a successful GraphQL answer's `errors` name the request limit, by type or text.
pub(crate) fn graphql_limit_refusal(reply: &Value) -> Option<String> {
    budget::graphql_refusal(reply, None, &mut probe(None))
}

pub fn command(program: &str, args: &[&str]) -> Result<String, String> {
    let output = run(program, args)?;
    stdout(program, output, None)
}

/// Run the existing GitHub CLI client with a token supplied by this caller alone.
pub(crate) fn authenticated_api(token: &str, args: &[&str]) -> Result<Value, String> {
    let mut gh = Command::new("gh");
    gh.arg("api")
        .args(args)
        .env_remove("GITHUB_TOKEN")
        .env("GH_TOKEN", token);
    let response = stdout("gh", execute(gh, "gh")?, Some(token))?;
    if response.trim().is_empty() && args.windows(2).any(|pair| pair == ["-X", "DELETE"]) {
        return Ok(Value::Null);
    }
    serde_json::from_str(&response).map_err(|_| "the forge returned unreadable JSON".into())
}

/// Keep command output and credentials out of failure messages.
fn stdout(program: &str, output: Output, token: Option<&str>) -> Result<String, String> {
    if !output.status.success() {
        if program == "gh" {
            if let Some(refusal) = budget::refusal(&output, false, token, &mut probe(token)) {
                return Err(refusal);
            }
        }
        return Err(format!("{program} request failed (details suppressed)"));
    }
    String::from_utf8(output.stdout).map_err(|_| "non-UTF8 response".into())
}

/// Run within this thread's deadline, whatever the program's exit status.
fn run(program: &str, args: &[&str]) -> Result<Output, String> {
    let mut command = Command::new(program);
    command.args(args);
    execute(command, program)
}

/// Apply the caller's deadline to its command.
fn execute(mut command: Command, program: &str) -> Result<Output, String> {
    if let Some(deadline) = DEADLINE.get() {
        if deadline.saturating_duration_since(Instant::now()).is_zero() {
            return Err(format!("{program} time limit reached"));
        }
    }
    if program == "gh" {
        if let Some(refusal) = budget::gate(&command) {
            return Err(refusal);
        }
    }
    match DEADLINE.get() {
        None => command.output(),
        Some(deadline) => {
            let left = deadline.saturating_duration_since(Instant::now());
            command.stdin(Stdio::null());
            pg_worker_core::host_command::capture_with_stdout_limit(&mut command, left, 16 << 20)
        }
    }
    .map_err(|_| format!("cannot execute {program}"))
}

pub fn repository(remote: &str) -> Result<String, String> {
    let path = remote.trim().trim_end_matches('/').trim_end_matches(".git");
    let path = path.rsplit_once(':').map_or(path, |(_, p)| p);
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() < 2 {
        return Err("origin must name an owner/repository".into());
    }
    let repo = parts[parts.len() - 2..].join("/");
    if !repo
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b))
    {
        return Err("invalid origin repository".into());
    }
    Ok(repo)
}

/// Compare GitHub owner/repository names without changing either stored spelling.
pub(crate) fn same_repository(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

/// Match the forge's head repository to an origin slug regardless of name capitalization.
pub(crate) fn same_head_repository(pull: &Value, repository: &str) -> bool {
    pull["head"]["repo"]["full_name"]
        .as_str()
        .is_some_and(|name| same_repository(name, repository))
}

pub(super) fn capped_log(reader: impl Read) -> std::io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    reader.take((LOG_CAP + 1) as u64).read_to_end(&mut bytes)?;
    let capped = bytes.len() > LOG_CAP;
    bytes.truncate(LOG_CAP);
    Ok((bytes, capped))
}

/// Decode every page, requiring a response even when the result set is empty.
pub(crate) fn parse_pages(raw: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
    // --paginate emits successive JSON values, including on older gh releases
    // that do not support --slurp.
    if raw.trim().is_empty() {
        return Err("missing gh response".into());
    }
    let pages = serde_json::Deserializer::from_str(raw).into_iter::<Value>();
    let mut result = Vec::new();
    for page in pages {
        let page = page.map_err(|_| "invalid gh JSON")?;
        let rows = field
            .map_or(&page, |f| &page[f])
            .as_array()
            .ok_or("missing gh rows")?;
        result.extend(rows.iter().cloned());
    }
    Ok(result)
}

/// The largest `total_count` the pages state.
pub(crate) fn stated_total(raw: &str) -> Result<u64, String> {
    let mut total = 0;
    for page in serde_json::Deserializer::from_str(raw).into_iter::<Value>() {
        let page = page.map_err(|_| "invalid gh JSON")?;
        total = total.max(page["total_count"].as_u64().ok_or("missing gh total")?);
    }
    Ok(total)
}

/// Decode every page of a listing that states its size: the distinct rows must reach the largest stated total.
pub(crate) fn parse_inventory(raw: &str, field: &str) -> Result<Vec<Value>, String> {
    let mut rows = std::collections::BTreeMap::new();
    for row in parse_pages(raw, Some(field))? {
        rows.insert(row["id"].as_u64().ok_or("unknown gh row")?, row);
    }
    if (rows.len() as u64) < stated_total(raw)? {
        return Err("incomplete gh listing".into());
    }
    Ok(rows.into_values().collect())
}

/// Read the larger failed-step excerpt within the forge request deadline.
fn read_failed_log(command: &mut Command) -> Result<String, String> {
    let output = pg_worker_core::host_command::capture_with_stdout_limit(
        command,
        std::time::Duration::from_secs(60),
        8 * LOG_CAP,
    )
    .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err("failed step log unavailable".into());
    }
    String::from_utf8(output.stdout).map_err(|_| "non-UTF8 failed step log".into())
}

#[test]
fn run_verb_past_the_deadline_sends_nothing() {
    set_deadline(Instant::now());
    let mut gh = Gh { repo: "o/r".into() };
    assert_eq!(
        gh.run_verb(1, "cancel").unwrap_err(),
        "unknown outcome: gh time limit reached"
    );
}

#[cfg(unix)]
#[test]
fn failed_step_log_uses_the_larger_capture_budget() {
    let mut command = Command::new("head");
    command.args(["-c", "1500000", "/dev/zero"]);
    assert_eq!(read_failed_log(&mut command).unwrap().len(), 1_500_000);
}

/// One REST read through the stored ETags and finished answers, or plain when no cache folder exists.
fn first_page(path: &str) -> Result<budget::Reply, String> {
    match budget::dir() {
        Some(dir) => budget::fetch(&dir, path, budget::now(), &mut |args| run("gh", args)),
        None => Ok(budget::Reply {
            body: command("gh", &["api", path])?,
            more: false,
        }),
    }
}

/// The complete listing when its first page is also the last; `None` when it needs more pages.
fn whole(path: &str) -> Result<Option<String>, String> {
    let Some(dir) = budget::dir() else {
        return Ok(None);
    };
    if budget::long_listing(&dir, path, budget::now()) {
        return Ok(None);
    }
    let reply = first_page(path)?;
    if reply.more {
        budget::mark_long(&dir, path, budget::now());
        return Ok(None);
    }
    Ok(Some(reply.body))
}

impl Github for Gh {
    fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        let path = format!("repos/{}/{endpoint}", self.repo);
        match whole(&path)? {
            Some(raw) => parse_pages(&raw, field),
            None => parse_pages(&command("gh", &["api", "--paginate", &path])?, field),
        }
    }
    fn inventory(&mut self, endpoint: &str, field: &str) -> Result<Vec<Value>, String> {
        let path = format!("repos/{}/{endpoint}", self.repo);
        match whole(&path)? {
            Some(raw) => parse_inventory(&raw, field),
            None => parse_inventory(&command("gh", &["api", "--paginate", &path])?, field),
        }
    }
    fn page(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        let raw = first_page(&format!("repos/{}/{endpoint}", self.repo))?.body;
        parse_pages(&raw, field)
    }
    fn log(&mut self, job: u64) -> Result<String, String> {
        let endpoint = format!("repos/{}/actions/jobs/{job}/logs", self.repo);
        let mut probe = Command::new("gh");
        probe.args(["api", &endpoint]);
        if let Some(refusal) = budget::gate(&probe) {
            return Err(refusal);
        }
        let mut child = Command::new("gh")
            .args(["api", &endpoint])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "cannot read job log")?;
        let read = capped_log(child.stdout.take().unwrap());
        if read.as_ref().map_or(true, |(_, capped)| *capped) {
            let _ = child.kill();
        }
        let status = child.wait().map_err(|_| "log reader wait failed")?;
        let (bytes, capped) = read.map_err(|_| "log reader failed")?;
        if !capped && !status.success() {
            return Err("gh job log request failed".into());
        }
        let mut log = String::from_utf8_lossy(&bytes).into_owned();
        if capped {
            log.push_str("\n[log truncated at 1 MiB]");
        }
        Ok(log)
    }
    fn failed_log(&mut self, run: u64, attempt: u64, job: u64) -> Result<String, String> {
        let mut command = Command::new("gh");
        command.args([
            "run",
            "view",
            &run.to_string(),
            "--attempt",
            &attempt.to_string(),
            "--job",
            &job.to_string(),
            "--log-failed",
            "--repo",
            &self.repo,
        ]);
        if let Some(refusal) = budget::gate(&command) {
            return Err(refusal);
        }
        read_failed_log(&mut command)
    }
    fn flake_artifacts(&mut self, run: u64) -> Result<Vec<Value>, String> {
        self.pages(
            &format!("actions/runs/{run}/artifacts?per_page=100"),
            Some("artifacts"),
        )
    }
    fn flake_archive(&mut self, artifact: u64) -> Result<Vec<u8>, String> {
        let endpoint = format!("repos/{}/actions/artifacts/{artifact}/zip", self.repo);
        let mut probe = Command::new("gh");
        probe.args(["api", &endpoint]);
        if let Some(refusal) = budget::gate(&probe) {
            return Err(refusal);
        }
        let mut child = Command::new("gh")
            .args(["api", &endpoint])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "cannot download flake artifact")?;
        let cap = super::flake_artifact::ZIP_CAP;
        let mut data = Vec::new();
        let read = child
            .stdout
            .take()
            .unwrap()
            .take(cap as u64 + 1)
            .read_to_end(&mut data);
        if read.is_err() || data.len() > cap {
            let _ = child.kill();
        }
        let status = child.wait().map_err(|_| "flake download wait failed")?;
        read.map_err(|_| "flake download read failed")?;
        if data.len() > cap {
            return Err("flake download exceeds compressed size limit".into());
        }
        if !status.success() {
            return Err("gh flake artifact request failed".into());
        }
        Ok(data)
    }
    fn run_verb(&mut self, run: u64, verb: &str) -> Result<(), String> {
        let run = run.to_string();
        let args: Vec<&str> = match verb {
            "rerun-failed" => vec!["run", "rerun", &run, "--failed", "--repo", &self.repo],
            "rerun" => vec!["run", "rerun", &run, "--repo", &self.repo],
            "cancel" => vec!["run", "cancel", &run, "--repo", &self.repo],
            _ => return Err("refused: unknown run verb".into()),
        };
        // The local request-limit gate sends nothing, so that refusal is a definite outcome.
        let out = self::run("gh", &args).map_err(|error| {
            match error.contains("request limit used up") {
                true => format!("refused: {error}"),
                false => format!("unknown outcome: {error}"),
            }
        })?;
        if out.status.success() {
            return Ok(());
        }
        // An HTTP 4xx answer is GitHub's refusal; anything else (transport, a lost reply) is unknown.
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(if stderr.contains("HTTP 4") {
            "refused: GitHub answered with a client error".into()
        } else {
            "unknown outcome: gh failed without a definitive answer".into()
        })
    }
    fn graphql(&mut self, query: &str, variables: &[(&str, &str)]) -> Result<Value, String> {
        let query = format!("query={query}");
        let variables: Vec<_> = variables
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let mut args = vec!["api", "graphql", "-f", &query];
        for variable in &variables {
            args.extend(["-f", variable]);
        }
        // `gh` fails on any answer with `errors`; the caller reads what is complete in it.
        let output = run("gh", &args)?;
        let reply = serde_json::from_slice::<Value>(&output.stdout).ok();
        if let Some(refusal) = reply
            .as_ref()
            .and_then(|reply| budget::graphql_refusal(reply, None, &mut probe(None)))
        {
            return Err(refusal);
        }
        reply
            .filter(|reply| output.status.success() || reply["errors"].is_array())
            .ok_or_else(|| {
                budget::refusal(&output, true, None, &mut probe(None))
                    .unwrap_or_else(|| "gh request failed (details suppressed)".into())
            })
    }
    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        let raw = first_page(&format!("repos/{}/{endpoint}", self.repo))?.body;
        serde_json::from_str(&raw).map_err(|_| "invalid gh JSON".into())
    }
    fn rerun(&mut self, run: u64) -> Result<(), String> {
        command(
            "gh",
            &[
                "run",
                "rerun",
                &run.to_string(),
                "--failed",
                "--repo",
                &self.repo,
            ],
        )
        .map(|_| ())
    }
}
