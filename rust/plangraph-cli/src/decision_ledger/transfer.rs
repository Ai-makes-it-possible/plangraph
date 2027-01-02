//! Split, transfer and export immutable decision log bytes.
use super::{digest, home, log_text, login, row_cells, DecisionLog, Import, Part, DOCUMENT_LIMIT};
use crate::land::finish_row;
use pg_worker_core::{host_command, remote_auth};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub(super) const PART_LIMIT: usize = 900 * 1024;

/// JSON string payload length, excluding the surrounding quotes.
fn encoded_len(line: &str) -> usize {
    line.bytes()
        .map(|byte| match byte {
            b'"' | b'\\' | b'\n' | b'\t' | b'\x08' | b'\x0c' => 2,
            0..=31 => 6,
            _ => 1,
        })
        .sum()
}

/// Partition on line boundaries and check the final encoded requests against the wire limit.
pub(super) fn parts(log: &str, blob: &str) -> Result<Vec<Part>, String> {
    let mut start = 0;
    let mut end = 0;
    let mut size = 0;
    let mut chunks = Vec::new();
    // Reserve the largest serialization of the metadata before packing the lines.
    let overhead = serde_json::to_vec(&Part {
        blob_sha256: blob.to_owned(),
        part: u32::MAX,
        parts: u32::MAX,
        content: String::new(),
    })
    .map_err(|e| e.to_string())?
    .len();
    for (index, line) in log.split_inclusive('\n').enumerate() {
        let len = encoded_len(line);
        if overhead + len > PART_LIMIT {
            return Err(format!(
                "decision log line {} exceeds the import request limit",
                index + 1
            ));
        }
        if overhead + size + len > PART_LIMIT {
            chunks.push(&log[start..end]);
            start = end;
            size = 0;
        }
        size += len;
        end += line.len();
    }
    chunks.push(&log[start..]);
    let parts = u32::try_from(chunks.len()).map_err(|_| "too many decision import parts")?;
    Ok(chunks
        .into_iter()
        .zip(1..)
        .map(|(content, part)| Part {
            blob_sha256: blob.to_owned(),
            part,
            parts,
            content: content.to_owned(),
        })
        .collect())
}

/// Read the next unreserved ID within the caller's Git time budget.
pub(crate) fn remote_floor(repo: &Path, timeout: Duration) -> Result<u64, String> {
    let refs = data_origin(
        repo,
        &["ls-remote", "--refs", "origin", "refs/decision-ids/*"],
        timeout,
    )
    .map_err(|reason| format!("cannot read remote decision reservations: {reason}"))?;
    reservation_floor(&refs)
}

/// Read the data origin with the caller's credential helpers and bounded, private diagnostics.
pub(crate) fn data_origin(repo: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    String::from_utf8(data_origin_bytes(repo, args, timeout)?)
        .map(|stdout| stdout.trim().to_owned())
        .map_err(|_| "data origin returned an unreadable answer".into())
}

/// Read exact bytes through the same bounded Git command used for origin metadata.
pub(crate) fn data_origin_bytes(
    repo: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let mut git = remote_auth::git_command(repo, None);
    host_command::isolate_git(&mut git);
    if let Ok(global) = std::env::var("GIT_CONFIG_GLOBAL") {
        let helpers = super::spawn_base::global_credentials(Some(&global));
        git.env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_CONFIG_COUNT", helpers.len().to_string());
        for (index, (key, value)) in helpers.iter().enumerate() {
            git.env(format!("GIT_CONFIG_KEY_{index}"), key)
                .env(format!("GIT_CONFIG_VALUE_{index}"), value);
        }
    }
    if let Some(protocol) = std::env::var_os("GIT_ALLOW_PROTOCOL") {
        git.env("GIT_ALLOW_PROTOCOL", protocol);
    }
    capture_origin(&mut git, args, timeout)
}

/// A protected reader uses the configured origin without global Git rewrites.
pub(crate) fn isolated_data_origin_bytes(
    repo: &Path,
    args: &[&str],
    timeout: Duration,
    config_global: Option<&str>,
) -> Result<Vec<u8>, String> {
    let credentials = super::spawn_base::global_credentials(config_global);
    let mut git = remote_auth::git_command(repo, None);
    host_command::isolate_git(&mut git);
    git.env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_CONFIG_COUNT", credentials.len().to_string());
    for (index, (key, value)) in credentials.iter().enumerate() {
        git.env(format!("GIT_CONFIG_KEY_{index}"), key)
            .env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    if let Some(protocol) = std::env::var_os("GIT_ALLOW_PROTOCOL") {
        git.env("GIT_ALLOW_PROTOCOL", protocol);
    }
    capture_origin(&mut git, args, timeout)
}

/// Run a prepared Git command with bounded output and private transport diagnostics.
pub(crate) fn capture_origin(
    git: &mut Command,
    args: &[&str],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    git.env("LC_ALL", "C")
        .env_remove("SSH_ASKPASS")
        .args([
            "--no-replace-objects",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.askPass=",
            "-c",
            "fetch.recurseSubmodules=false",
        ])
        .args(args);
    let output = host_command::capture_with_environment_limit_until(
        git,
        Instant::now() + timeout,
        DOCUMENT_LIMIT as usize,
    )
    .map_err(|error| match error.kind() {
        std::io::ErrorKind::TimedOut => "data origin timed out",
        _ if error.to_string() == "command output too large" => "data origin answer is too large",
        _ => "could not run Git for the data origin",
    })?;
    if !output.status.success() {
        return Err(origin_failure(output.status.code(), &output.stderr).into());
    }
    Ok(output.stdout)
}

/// Translate Git's transport diagnostics without returning server text, URLs or credentials.
fn origin_failure(status: Option<i32>, stderr: &[u8]) -> &'static str {
    let diagnostic = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let says = |markers: &[&str]| markers.iter().any(|marker| diagnostic.contains(marker));
    if says(&[
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
    ]) {
        "data origin needs a Git login"
    } else if says(&[
        "authentication failed",
        "invalid username or password",
        "permission denied (",
        "returned error: 401",
        "returned error: 403",
    ]) {
        "data origin login was refused"
    } else if says(&[
        "could not resolve",
        "failed to connect",
        "connection refused",
        "connection reset",
        "connection timed out",
        "operation timed out",
        "ssl certificate",
        "ssl connect",
        "tls connection",
        "certificate verification",
        "empty reply from server",
    ]) {
        "could not connect to the data origin"
    } else if status == Some(2)
        || says(&[
            "couldn't find remote ref",
            "not our ref",
            "repository not found",
            "invalid server response",
            "protocol error",
            "returned error:",
        ])
    {
        "data origin did not return the requested Git answer"
    } else {
        "Git could not read the data origin"
    }
}

/// Return the next ID after the highest reservation advertised by the remote.
pub(crate) fn reservation_floor(refs: &str) -> Result<u64, String> {
    let max = refs
        .lines()
        .filter_map(|line| {
            line.split_once("\trefs/decision-ids/D-")?
                .1
                .parse::<u64>()
                .ok()
        })
        .max()
        .unwrap_or(0);
    max.checked_add(1)
        .ok_or_else(|| "decision ID space exhausted".into())
}

/// Require a readable, paginated open pull request list and exclude in-flight row publications.
fn no_open_rows(repo: &Path) -> Result<(), String> {
    let output = std::process::Command::new("gh")
        .current_dir(repo)
        .args([
            "api",
            "--paginate",
            "repos/{owner}/{repo}/pulls?state=open&per_page=100",
            "--jq",
            ".[] | [.number, .head.ref] | @tsv",
        ])
        .output()
        .map_err(|e| format!("cannot list open decision pull requests: {e}"))?;
    if !output.status.success() {
        return Err("cannot list open decision pull requests for the data repository".into());
    }
    let lines =
        std::str::from_utf8(&output.stdout).map_err(|_| "unreadable open pull request listing")?;
    for line in lines.lines() {
        let (number, head) = line
            .split_once('\t')
            .ok_or("unreadable open pull request listing")?;
        if number.parse::<u64>().is_err() || head.is_empty() {
            return Err("unreadable open pull request listing".into());
        }
        if ["land/d", "land/computed-d", "decision/D-"]
            .iter()
            .any(|prefix| head.starts_with(prefix))
        {
            return Err(format!("open decision pull request #{number} ({head})"));
        }
    }
    Ok(())
}

/// Parse a small explicit flag set and reject repeated or unknown arguments.
fn flags<'a>(
    args: &'a [String],
    values: &[&str],
    switches: &[&str],
) -> Result<BTreeMap<&'a str, &'a str>, String> {
    let mut result = BTreeMap::new();
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let value = if values.contains(&flag.as_str()) {
            rest.next()
                .ok_or_else(|| format!("{flag} needs a value"))?
                .as_str()
        } else if switches.contains(&flag.as_str()) {
            ""
        } else {
            return Err(format!("unknown option {flag}"));
        };
        if result.insert(flag.as_str(), value).is_some() {
            return Err(format!("duplicate option {flag}"));
        }
    }
    Ok(result)
}

/// Preview the pinned log locally, or stage its parts and close the import.
pub(super) fn import(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let options = flags(args, &["--data-repo", "--commit", "--next"], &["--apply"])?;
    let repo = Path::new(
        options
            .get("--data-repo")
            .filter(|p| !p.is_empty())
            .ok_or("--data-repo is required")?,
    );
    let revision = options.get("--commit").ok_or("--commit is required")?;
    let head = crate::land::git::out(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ],
    )?;
    let bytes = crate::land::git::bytes(
        repo,
        &[
            "cat-file",
            "blob",
            &format!("{head}:{}", finish_row::DECISIONS_LOG),
        ],
    )?;
    let log = log_text(&bytes)?;
    let parsed = DecisionLog::parse(log)?;
    let next: u64 = options
        .get("--next")
        .map(|n| n.parse())
        .transpose()
        .map_err(|_| "invalid --next")?
        .unwrap_or(1);
    let next = next
        .max(finish_row::next_decision(&[log]))
        .max(remote_floor(repo, Duration::from_secs(20))?);
    let blob_sha256 = digest(&bytes);
    let chunks = parts(log, &blob_sha256)?;
    let rows = parsed
        .physical_lines()
        .filter(|(line, prose)| *prose && row_cells(line).is_some())
        .count();
    let next_id =
        i64::try_from(next).map_err(|_| "next decision ID exceeds the supported range")?;
    if !options.contains_key("--apply") {
        println!(
            "{}",
            json!({"rows":rows, "other_lines":log.lines().count()-rows, "blob_sha256":blob_sha256, "next_id":next_id})
        );
        return Ok(());
    }
    no_open_rows(repo)?;
    let (client, _) = login(&home(env), env)?;
    let request = Import {
        blob_sha256,
        commit_sha: head,
        parts: chunks.len() as u32,
        next_id,
    };
    for part in chunks {
        let _: Value = client.post("v1/decision_import", &part)?;
    }
    let report: Value = client.post("v1/decision_import", &request)?;
    println!("{report}");
    Ok(())
}

/// Export the ledger document without any formatting or appended newline.
pub(super) fn export(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let options = flags(args, &["--out"], &["--partial", "--verified-receipt"])?;
    let archive = options.contains_key("--verified-receipt");
    if archive && options.contains_key("--partial") {
        return Err("--verified-receipt requires a complete export".into());
    }
    let (client, _) = login(&home(env), env)?;
    let resource = if archive {
        "v1/decision_document?verified_receipt=1"
    } else {
        "v1/decision_document"
    };
    let response: Value = client.get_bounded(resource, DOCUMENT_LIMIT)?;
    let withheld = response["withheld"]
        .as_u64()
        .ok_or("Keeper decision export lacks a visibility count")?;
    if (withheld > 0 || response["partial"] == true) && !options.contains_key("--partial") {
        return Err(format!("Keeper profile received a partial document ({withheld} decision rows withheld); use --partial to export the visible rows"));
    }
    if !options.contains_key("--partial") && response["partial"].as_bool() != Some(false) {
        return Err("Keeper decision document is missing visibility information".into());
    }
    if response["import_id"].is_null() {
        return Err("Keeper has no decision import to export".into());
    }
    let document = if archive {
        let bytes = response["archived_document"]
            .as_str()
            .ok_or("Keeper response does not contain a verified receipt")?;
        if withheld != 0 || response["blob_sha256"] != digest(bytes.as_bytes()) {
            return Err("Keeper archived bytes do not match a complete verified receipt".into());
        }
        log_text(bytes.as_bytes())?
    } else {
        let document = response["document"]
            .as_str()
            .ok_or("Keeper response does not contain a decision document")?;
        DecisionLog::parse(document)?;
        document
    };
    match options.get("--out") {
        Some(path) => {
            crate::atomic::write_keeping_permissions(Path::new(path), document.as_bytes())
        }
        None => {
            let mut stdout = std::io::stdout().lock();
            stdout
                .write_all(document.as_bytes())
                .and_then(|()| stdout.flush())
        }
    }
    .map_err(|e| format!("cannot write decision export: {e}"))
}
