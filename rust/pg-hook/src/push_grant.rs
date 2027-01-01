//! One rule 3.55 grant decision for Bash, the CLI and handoff-check.
mod card;
mod config;
mod ledger;

#[cfg(all(test, unix))]
pub(crate) mod tests;

pub use card::card_refusals;
pub(crate) use config::{host_file, Authority};

use ledger::Ledger;
use pg_worker_core::routing_log::CommittedLog;
use regex::Regex;
use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

pub(crate) const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Unavailable,
    Refused(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Scope<'a> {
    pub(crate) reference: &'a str,
    pub(crate) item: &'a str,
    pub(crate) session: &'a str,
}

static ITEM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z0-9_.-]+:[A-Z][A-Za-z0-9_.-]*$").expect("qualified plan item")
});
static SESSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.-]*$").expect("literal session"));

/// Check the spelling and project qualification of one Keeper item.
pub(crate) fn valid_item(item: &str) -> bool {
    item.len() <= 256 && ITEM.is_match(item)
}

/// Accept exactly one literal session ID.
pub(crate) fn valid_session(session: &str) -> bool {
    session.len() <= 128 && SESSION.is_match(session)
}

/// Recognize a complete literal branch ref before Git inspects its actual ref format.
pub(crate) fn valid_reference(reference: &str) -> bool {
    reference.strip_prefix("refs/heads/").is_some_and(|branch| {
        !branch.is_empty()
            && branch.len() <= 512
            && branch
                .split('/')
                .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
            && !branch.ends_with('.')
            && !branch.contains("..")
            && !branch.contains("@{")
            && branch.bytes().all(|b| {
                !b.is_ascii_whitespace() && !b.is_ascii_control() && !b"~^:?*[\\$`".contains(&b)
            })
    })
}

/// Parse one canonical decision ID without accepting prose or an overflowing number.
fn decision_number(value: &str) -> Option<u64> {
    let digits = value.strip_prefix("D-")?;
    if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

impl Authority {
    /// Match a concrete request against the current committed grant and lifecycle.
    pub(crate) fn check(&self, scope: Scope<'_>, deadline: Instant) -> Result<(), Error> {
        if !valid_reference(scope.reference)
            || !valid_item(scope.item)
            || !valid_session(scope.session)
            || scope
                .item
                .split_once(':')
                .is_none_or(|(project, _)| project != self.project)
        {
            return Err(Error::Refused("invalid grant scope"));
        }
        let snapshot = self.snapshot(deadline)?;
        Ledger::read(&snapshot.text, deadline)?.check(
            &self.project,
            &self.legacy_bindings,
            scope,
            None,
            deadline,
        )
    }

    /// Load a committed ledger after the host's origin and live main agree.
    fn snapshot(&self, deadline: Instant) -> Result<CommittedLog, Error> {
        CommittedLog::read(&self.data_repo, &self.remote_url, deadline)
            .map_err(|_| Error::Unavailable)
    }
}

/// Run the read-only operator check. The Bash guard resolves scope independently of this CLI.
pub fn cli(args: &[String]) -> i32 {
    let (status, message) = cli_result(args, Authority::load);
    if status == 0 {
        println!("{message}");
    } else {
        eprintln!("{message}");
    }
    status
}

/// Keep parsing, policy and the stable process result together. Only the host supplies authority.
fn cli_result(args: &[String], load: impl FnOnce() -> Result<Authority, Error>) -> (i32, String) {
    let [check, ref_flag, reference, item_flag, item, session_flag, session] = args else {
        return usage();
    };
    if check != "check"
        || ref_flag != "--ref"
        || item_flag != "--item"
        || session_flag != "--session"
        || !valid_reference(reference)
        || !valid_item(item)
        || !valid_session(session)
    {
        return usage();
    }
    let deadline = Instant::now() + TIMEOUT;
    match load().and_then(|authority| {
        authority.check(
            Scope {
                reference,
                item,
                session,
            },
            deadline,
        )
    }) {
        Ok(()) => (0, "rule 3.55: grant active".into()),
        Err(Error::Refused(code)) => (
            2,
            format!("rule 3.55: push refused; ask routing for a scoped grant ({code})"),
        ),
        Err(Error::Unavailable) => (
            3,
            "rule 3.55: routing authority unavailable; ask routing to verify the snapshot".into(),
        ),
    }
}

/// Report the exact read-only check syntax.
fn usage() -> (i32, String) {
    (
        64,
        "usage: plangraph push-grant check --ref REF --item KEY --session SESSION".into(),
    )
}
