//! A test that failed in an older run in one binary and moved to another binary since.

use super::{probe, Check};
use pg_worker_core::host_command::capture;
use std::{collections::BTreeSet, process::Command, time::Duration};

/// The other binary that must replay the same test, when the replay set names one.
pub(super) fn sibling<'a>(selector: &str, checks: &'a BTreeSet<Check>) -> Option<&'a str> {
    let (binary, test) = selector.split_once(' ')?;
    checks.iter().find_map(|check| match check {
        Check::Rust(other) => other
            .split_once(' ')
            .filter(|(id, name)| *name == test && *id != binary)
            .map(|_| other.as_str()),
        _ => None,
    })
}

/// Whether a `cargo nextest list --message-format oneline` output names the selector's test.
pub(super) fn lists(listing: &str, selector: &str) -> bool {
    let spaced = format!("{selector} ");
    listing
        .lines()
        .map(str::trim)
        .any(|line| line == selector || line.starts_with(&spaced))
}

/// The sibling selector that replaces `selector` when the launched binary no longer lists the
/// test: the listing must succeed and miss it, and the sibling replays it on its own.
pub(super) fn moved<'a>(
    run: &Command,
    selector: &str,
    checks: &'a BTreeSet<Check>,
) -> Option<&'a str> {
    let other = sibling(selector, checks)?;
    let output = capture(&mut probe::list_command(run), Duration::from_secs(300)).ok()?;
    (output.status.success() && !lists(&String::from_utf8_lossy(&output.stdout), selector))
        .then_some(other)
}

/// Skip a Rust check whose test moved to another binary that replays it, and say so.
pub(super) fn skip(check: &Check, run: &Command, checks: &BTreeSet<Check>) -> bool {
    let Check::Rust(selector) = check else {
        return false;
    };
    let Some(other) = moved(run, selector, checks) else {
        return false;
    };
    println!("prior CI replay moved: {selector} is no longer in its binary; {other} replays it");
    true
}
