//! Screen bypass instructions anywhere on a handoff card, using the card's session.
use super::{decision_number, ledger::Ledger, valid_session, Authority, Error, Scope, TIMEOUT};
use regex::Regex;
use std::{sync::LazyLock, time::Instant};

static BYPASS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?:^|[\s`'\x22(])(?:--no-veri(?:fy?)?|--force(?:-with-lease|-if-includes)?)",
        r"(?:$|[\s`'\x22),.;=])",
    ))
    .expect("handoff bypass option")
});
static SETTING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^A-Z0-9_])(?:core\.hooksPath\s*=|(?:SKIP_[A-Z0-9_]+|PREFLIGHT_SKIP|PG_[A-Z0-9_]+_SKIP)\b)")
        .expect("handoff bypass setting")
});
static FORCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[\s`'\x22(])--force(?:[-=\s`'\x22),.;]|$)").expect("handoff force option")
});
static ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bD-[1-9][0-9]*\b").expect("handoff grant ID"));
static REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[\s`'\x22:(])((?:refs/heads/)?(?:land/|lane/|batch/|train/|codex/batch-)[^\s`'\x22),;]+)")
        .expect("handoff branch ref")
});

/// Report physical card line numbers for bypass advice without a matching live grant.
pub fn card_refusals(text: &str, session: Option<&str>) -> Vec<String> {
    card_refusals_with(text, session, Authority::load)
}

/// Resolve every candidate against one committed snapshot, loading only when one can qualify.
pub(super) fn card_refusals_with(
    text: &str,
    session: Option<&str>,
    load: impl FnOnce() -> Result<Authority, Error>,
) -> Vec<String> {
    let candidates: Vec<_> = text
        .lines()
        .enumerate()
        .filter(|(_, line)| BYPASS.is_match(line) || SETTING.is_match(line))
        .map(|(line, text)| (line + 1, text, cited_grant(text)))
        .collect();
    let deadline = Instant::now() + TIMEOUT;
    let session = session.filter(|session| valid_session(session));
    let authority = (session.is_some() && candidates.iter().any(|(_, _, id)| id.is_some()))
        .then(load)
        .and_then(Result::ok);
    let snapshot = authority
        .as_ref()
        .and_then(|authority| authority.snapshot(deadline).ok());
    let ledger = snapshot
        .as_ref()
        .and_then(|snapshot| Ledger::read(&snapshot.text, deadline).ok());
    candidates.into_iter().filter_map(|(line, text, id)| {
        let allowed = (|| {
            let (authority, ledger, id, session) = (authority.as_ref()?, ledger.as_ref()?, id?, session?);
            let binding = authority.legacy_bindings.iter().find(|binding| binding.grant_id == id)?;
            if REF.captures_iter(text).any(|found| {
                let named = found[1].trim_end_matches('.');
                named != binding.reference && binding.reference.strip_prefix("refs/heads/") != Some(named)
            }) {
                return None;
            }
            let scope = Scope { reference: &binding.reference, item: &binding.item, session };
            ledger.check(&authority.project, &authority.legacy_bindings, scope, Some(id), deadline).ok()
        })().is_some();
        (!allowed).then(|| format!(
            "line {line}: rule 3.55 refuses bypass instructions; ask routing for a live scoped grant"
        ))
    }).collect()
}

/// A force instruction cannot use a rule 3.55 grant. Otherwise require one same-line ID.
fn cited_grant(line: &str) -> Option<&str> {
    if FORCE.is_match(line) {
        return None;
    }
    let mut ids = ID.find_iter(line).map(|id| id.as_str());
    let id = ids.next()?;
    (decision_number(id).is_some() && ids.all(|other| other == id)).then_some(id)
}
