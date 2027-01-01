//! Bounded routing-main reads. Authorization compares the checkout with its pinned origin.
use crate::host_command;
use std::{
    io,
    path::Path,
    process::{Command, Output, Stdio},
    time::Instant,
};

pub const DECISIONS_LOG: &str = "router/docs/decisions-log.md";
const MAIN: &str = "refs/heads/main";
const TRACKING_MAIN: &str = "refs/remotes/origin/main";
const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

/// A committed ledger read by immutable object ID.
pub struct CommittedLog {
    pub text: String,
}

/// Git SHA-1 object ID in the routing ledger and repository.
pub fn full_oid(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Prepare host Git without inherited config, replacement objects or executable lookup.
pub fn command(repo: &Path) -> Command {
    #[cfg(unix)]
    let mut cmd = Command::new("/usr/bin/git");
    #[cfg(not(unix))]
    let mut cmd = Command::new("git");
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "file:https")
        .stdin(Stdio::null())
        .current_dir(repo);
    cmd
}

/// Execute an argv-only Git read within the shared deadline.
pub fn capture(cmd: &mut Command, deadline: Instant) -> io::Result<Output> {
    before(deadline)?;
    let output = host_command::capture_with_environment_until(cmd, deadline)?;
    before(deadline)?;
    Ok(output)
}

/// Read bounded Git text for either the authorized reader or the advisory collector.
pub fn text(cmd: &mut Command, deadline: Instant) -> io::Result<String> {
    before(deadline)?;
    let output = host_command::capture_with_environment_limit_until(cmd, deadline, OUTPUT_LIMIT)?;
    before(deadline)?;
    if !output.status.success() {
        return Err(io::Error::other("routing Git read failed"));
    }
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

/// Read and validate the local remote-tracking main object ID.
pub fn tracked_main(repo: &Path, deadline: Instant) -> io::Result<String> {
    let oid = text(
        command(repo).args(["show-ref", "--verify", "--hash", TRACKING_MAIN]),
        deadline,
    )?;
    let oid = oid.trim_end();
    if full_oid(oid) {
        Ok(oid.to_owned())
    } else {
        Err(io::Error::other("invalid routing main object"))
    }
}

/// Recognize the transports that can be queried without invoking a caller-selected helper.
pub fn allowed_url(url: &str) -> bool {
    let https = url.strip_prefix("https://").is_some_and(|rest| {
        rest.split_once('/')
            .is_some_and(|(host, path)| !host.is_empty() && !host.contains('@') && !path.is_empty())
    });
    (Path::new(url).is_absolute() || https)
        && !url
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
}

/// Resolve one exact ref from a trusted endpoint without loading checkout configuration.
pub fn remote_tip(url: &str, reference: &str, deadline: Instant) -> io::Result<Option<String>> {
    if !allowed_url(url) || !reference.starts_with("refs/heads/") {
        return Err(io::Error::other("unsupported routing endpoint or ref"));
    }
    let output = capture(
        command(Path::new("/")).args([
            "-c",
            "http.followRedirects=false",
            "ls-remote",
            "--exit-code",
            "--refs",
            "--",
            url,
            reference,
        ]),
        deadline,
    )?;
    if output.status.code() == Some(2) && output.stdout.is_empty() {
        return Ok(None);
    }
    let answer = std::str::from_utf8(&output.stdout).map_err(io::Error::other)?;
    let row = answer
        .strip_suffix('\n')
        .and_then(|line| line.split_once('\t'));
    match row {
        Some((oid, found)) if output.status.success() && found == reference && full_oid(oid) => {
            Ok(Some(oid.to_owned()))
        }
        _ => Err(io::Error::other("remote ref unavailable or ambiguous")),
    }
}

/// Verify the configured origin and compare live main with the tracking object.
pub fn resolve_live_main(repo: &Path, url: &str, deadline: Instant) -> io::Result<String> {
    let configured = text(
        command(repo).args(["remote", "get-url", "--all", "origin"]),
        deadline,
    )?;
    if configured.strip_suffix('\n') != Some(url) {
        return Err(io::Error::other("routing origin differs from host policy"));
    }
    let oid = tracked_main(repo, deadline)?;
    if remote_tip(url, MAIN, deadline)?.as_deref() != Some(oid.as_str()) {
        return Err(io::Error::other("routing main needs sync"));
    }
    Ok(oid)
}

impl CommittedLog {
    /// Read just the committed ledger, and reject a tracking ref that moved during the read.
    pub fn read(repo: &Path, url: &str, deadline: Instant) -> io::Result<Self> {
        let oid = resolve_live_main(repo, url, deadline)?;
        let spec = format!("{oid}:{DECISIONS_LOG}");
        let text = text(command(repo).args(["cat-file", "blob", &spec]), deadline)?;
        if resolve_live_main(repo, url, deadline)? != oid {
            return Err(io::Error::other("routing main moved during the read"));
        }
        Ok(Self { text })
    }
}

/// Refuse an exhausted work window before launching a child or using its output.
pub fn before(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}
