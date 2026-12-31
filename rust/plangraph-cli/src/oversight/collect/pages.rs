//! Byte-bounded inbox pages put visible findings before archived fixes.
use super::{parse_remote, remote_command, RemoteInbox, Target, REMOTE_TIMEOUT};
use crate::oversight::finding::Finding;
use crate::oversight::inbox::reportable;
use pg_worker_core::host_command::{capture_with_environment_until, child_stdin};
use std::time::{Duration, Instant};

const FIRST: &str = "0";
pub(in crate::oversight) const SNAPSHOT_FIRST: &str = "s:0";
const PAGE_ROWS: usize = 128;
const PAGE_BYTES: usize = 768 * 1024;
pub(in crate::oversight) const NEXT: &str = "INBOX-NEXT ";
mod snapshot;
pub(in crate::oversight) use snapshot::{first_page, legacy_page, next_page};

pub(in crate::oversight) fn snapshot_cursor(cursor: &str) -> bool {
    snapshot::cursor_parts(cursor).is_some()
}

enum Reply {
    Body(String),
    Unsupported,
    TooLarge,
}

/// Remember terminal revisions on current peers and still read older report formats.
pub(super) fn listing(target: &Target, role: &str, options: &[&[&str]]) -> Result<String, String> {
    // Older releases may reject paging and reconciliation before accepting coverage
    // or a plain listing. All probes and continuations share this per-host limit.
    let deadline = Instant::now() + Duration::from_secs(16);
    let mut paged = options[0].to_vec();
    paged.extend(["--page-after", SNAPSHOT_FIRST]);
    negotiate(
        options,
        &paged,
        deadline,
        |flags, deadline| request_listing(target, role, flags, deadline),
        target,
        role,
    )
}

fn negotiate<F>(
    options: &[&[&str]],
    paged: &[&str],
    deadline: Instant,
    mut request: F,
    target: &Target,
    role: &str,
) -> Result<String, String>
where
    F: FnMut(&[&str], Instant) -> Result<Reply, String>,
{
    let assemble_from = |first, request: &mut F| {
        assemble(first, target, role, |after| {
            match request(&["--reconcile", "--page-after", after], deadline)? {
                Reply::Body(text) => Ok(text),
                _ => Err("remote inbox no longer supports paging".into()),
            }
        })
    };
    if let Reply::Body(first) = request(paged, deadline)? {
        return assemble_from(first, &mut request);
    }
    for flags in options {
        match request(flags, deadline)? {
            Reply::Body(text) => return Ok(text),
            Reply::TooLarge => {
                let mut legacy = flags.to_vec();
                legacy.extend(["--page-after", FIRST]);
                if let Reply::Body(first) = request(&legacy, deadline)? {
                    return assemble_from(first, &mut request);
                }
            }
            Reply::Unsupported => {}
        }
    }
    Err("remote inbox has no supported listing format".into())
}

fn request_listing(
    target: &Target,
    role: &str,
    flags: &[&str],
    deadline: Instant,
) -> Result<Reply, String> {
    let now = Instant::now();
    if now >= deadline {
        return Err("remote inbox deadline expired".into());
    }
    let mut command = remote_command(target)?;
    command
        .args(["inbox", "--role", role, "--json"])
        .args(flags);
    child_stdin(&mut command, None);
    let result =
        match capture_with_environment_until(&mut command, deadline.min(now + REMOTE_TIMEOUT)) {
            Ok(result) => result,
            Err(error)
                if flags.contains(&"--reconcile")
                    && !flags.contains(&"--page-after")
                    && error.to_string() == "command output too large" =>
            {
                return Ok(Reply::TooLarge)
            }
            Err(error) => return Err(format!("remote inbox unavailable: {error}")),
        };
    if result.status.success() {
        return String::from_utf8(result.stdout)
            .map(Reply::Body)
            .map_err(|_| "remote inbox is not UTF-8".into());
    }
    if !flags.is_empty()
        && String::from_utf8_lossy(&result.stderr).contains("usage: plangraph oversight")
    {
        Ok(Reply::Unsupported)
    } else {
        Err(format!("remote inbox unavailable: {}", result.status))
    }
}

fn cursor(row: &Finding) -> String {
    let group = if reportable(row) { 'a' } else { 'z' };
    format!("{group}.{}", row.id)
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
    let snapshot_after = snapshot::cursor_parts(after);
    let snapshot_next = next.and_then(snapshot::cursor_parts);
    if let Some((generation, offset)) = snapshot_after {
        if next.is_some()
            && !snapshot_next.is_some_and(|(new_generation, new_offset)| {
                new_generation == generation && new_offset > offset
            })
        {
            return Err("remote inbox snapshot did not advance".into());
        }
    }
    let mut previous = if snapshot_after.is_some() {
        FIRST
    } else {
        after
    }
    .to_owned();
    for row in &page.findings {
        let key = cursor(row);
        if key <= previous {
            return Err("remote inbox page is out of order".into());
        }
        previous = key;
    }
    if next.is_some_and(|next| {
        page.findings.is_empty()
            || (snapshot_next.is_none() && (previous != next || next <= after))
            || (snapshot_next.is_some() && after != FIRST && snapshot_after.is_none())
    }) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_three_second_legacy_peer_still_reaches_coverage_fallback() {
        let target = super::super::standalone_target("fixture");
        let began = Instant::now();
        let deadline = began + Duration::from_secs(16);
        let mut requests = 0;
        let result = negotiate(
            &[&["--reconcile", "--coverage"], &["--coverage"], &[]],
            &["--reconcile", "--coverage", "--page-after", SNAPSHOT_FIRST],
            deadline,
            |flags, expires| {
                requests += 1;
                let done = began + Duration::from_secs(3 * requests);
                if done > expires {
                    return Err("remote inbox deadline expired".into());
                }
                Ok(if flags == ["--coverage"] {
                    Reply::Body("RUNNER OK fixture 0s\n[]\nFEEDER-SHADOW {}".into())
                } else {
                    Reply::Unsupported
                })
            },
            &target,
            "overseer",
        )
        .unwrap();
        assert_eq!(requests, 3);
        assert!(result.ends_with("FEEDER-SHADOW {}"));
    }
}
