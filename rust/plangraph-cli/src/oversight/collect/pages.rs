//! Byte-bounded inbox pages put visible findings before archived fixes.
use super::{parse_remote, remote_command, RemoteInbox, Target, REMOTE_TIMEOUT};
use crate::oversight::finding::Finding;
use crate::oversight::inbox::reportable;
use pg_worker_core::host_command::{capture_with_environment_until, child_stdin};
use std::time::Instant;

pub(in crate::oversight) const FIRST: &str = "0";
const PAGE_ROWS: usize = 128;
const PAGE_BYTES: usize = 768 * 1024;
pub(in crate::oversight) const NEXT: &str = "INBOX-NEXT ";

/// Remember terminal revisions on current peers and still read older report formats.
pub(super) fn listing(target: &Target, role: &str, options: &[&[&str]]) -> Result<String, String> {
    let deadline = Instant::now() + REMOTE_TIMEOUT;
    let mut paged = options[0].to_vec();
    paged.extend(["--page-after", FIRST]);
    if let Some(first) = request_listing(target, role, &paged, deadline)? {
        return assemble(first, target, role, |after| {
            request_listing(
                target,
                role,
                &["--reconcile", "--page-after", after],
                Instant::now() + REMOTE_TIMEOUT,
            )?
            .ok_or_else(|| "remote inbox no longer supports paging".into())
        });
    }
    for flags in options {
        if let Some(text) = request_listing(target, role, flags, deadline)? {
            return Ok(text);
        }
    }
    Err("remote inbox has no supported listing format".into())
}

fn request_listing(
    target: &Target,
    role: &str,
    flags: &[&str],
    deadline: Instant,
) -> Result<Option<String>, String> {
    let mut command = remote_command(target)?;
    command
        .args(["inbox", "--role", role, "--json"])
        .args(flags);
    child_stdin(&mut command, None);
    let result = match capture_with_environment_until(&mut command, deadline) {
        Ok(result) => result,
        Err(error)
            if flags.contains(&"--reconcile")
                && !flags.contains(&"--page-after")
                && error.to_string() == "command output too large" =>
        {
            return Ok(None)
        }
        Err(error) => return Err(format!("remote inbox unavailable: {error}")),
    };
    if result.status.success() {
        return String::from_utf8(result.stdout)
            .map(Some)
            .map_err(|_| "remote inbox is not UTF-8".into());
    }
    if !flags.is_empty()
        && String::from_utf8_lossy(&result.stderr).contains("usage: plangraph oversight")
    {
        Ok(None)
    } else {
        Err(format!("remote inbox unavailable: {}", result.status))
    }
}

fn cursor(row: &Finding) -> String {
    let group = if reportable(row) { 'a' } else { 'z' };
    format!("{group}.{}", row.id)
}

pub(in crate::oversight) fn encode(
    rows: Vec<&Finding>,
    after: &str,
) -> Result<(String, Option<String>), String> {
    let mut ordered: Vec<_> = rows
        .into_iter()
        .map(|row| (cursor(row), row))
        .filter(|(key, _)| key.as_str() > after)
        .collect();
    ordered.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut body = String::from("[");
    let mut last = None;
    for (index, (key, row)) in ordered.into_iter().enumerate() {
        let encoded = if reportable(row) {
            serde_json::to_string(row)
        } else {
            // A fixed row is reconciliation evidence. Its display text and signal payload
            // cannot affect either view after filtering.
            let mut terminal = row.clone();
            terminal.evidence = serde_json::Value::Null;
            terminal.summary.clear();
            terminal.suggest.clear();
            serde_json::to_string(&terminal)
        }
        .map_err(|err| err.to_string())?;
        if index == PAGE_ROWS || (index > 0 && body.len() + encoded.len() + 2 > PAGE_BYTES) {
            body.push(']');
            return Ok((body, last));
        }
        if index > 0 {
            body.push(',');
        }
        body.push_str(&encoded);
        last = Some(key);
    }
    body.push(']');
    Ok((body, None))
}

fn read(
    text: &str,
    target: &Target,
    role: &str,
    after: &str,
) -> Result<(RemoteInbox, Option<String>), String> {
    let (reply, next) = text
        .trim_end()
        .rsplit_once('\n')
        .and_then(|(reply, marker)| marker.strip_prefix(NEXT).map(|next| (reply, Some(next))))
        .unwrap_or((text, None));
    let page = parse_remote(reply, target, role)?;
    let mut previous = after.to_owned();
    for row in &page.findings {
        let key = cursor(row);
        if key <= previous {
            return Err("remote inbox page is out of order".into());
        }
        previous = key;
    }
    if next.is_some_and(|next| previous != next || next <= after) {
        return Err("remote inbox page did not advance its cursor".into());
    }
    Ok((page, next.map(str::to_owned)))
}

/// Keep already collected alarms if a later request fails. A partial listing cannot
/// establish current ownership or suppress an alarm with terminal evidence.
fn assemble(
    first: String,
    target: &Target,
    role: &str,
    mut fetch: impl FnMut(&str) -> Result<String, String>,
) -> Result<String, String> {
    if !first
        .lines()
        .last()
        .is_some_and(|line| line.starts_with(NEXT))
    {
        return Ok(first);
    }
    let (mut listing, mut next) = read(&first, target, role, FIRST)?;
    while let Some(after) = next {
        match fetch(&after).and_then(|text| read(&text, target, role, &after)) {
            Ok((page, following)) => {
                if page.line.starts_with("RUNNER STALE ") {
                    listing.line = page.line;
                    listing.comparison = None;
                }
                listing.findings.extend(page.findings);
                next = following;
            }
            Err(_) => {
                listing.line = format!("RUNNER STALE {} unknown", target.id);
                listing.comparison = None;
                break;
            }
        }
    }
    let json = serde_json::to_string(&listing.findings).map_err(|err| err.to_string())?;
    let mut text = format!("{}\n{json}", listing.line);
    if let Some(comparison) = listing.comparison {
        text.push_str(&format!("\nFEEDER-SHADOW {comparison}"));
    }
    Ok(text)
}
