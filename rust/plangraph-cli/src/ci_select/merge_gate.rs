//! Decide one head from local facts and immutable release policy.

mod facts;
mod policy;
#[cfg(test)]
mod tests;

use pg_worker_core::{
    gate_path_tables::{is_evidence_text, is_printable, normalize_path},
    offline_seat,
};
use serde_json::Value;
use std::{cell::Cell, collections::BTreeSet, io::Write, panic, sync::Once};

use super::is_full_sha;
use facts::{plan_key, strings, unique};
use policy::Policy;

#[cfg(not(test))]
use std::fs::read_to_string as read_facts;
#[cfg(test)]
use tests::{read_facts, unwinds};

#[derive(Debug, PartialEq, Eq)]
enum Reason {
    CiPending,
    HeadMoved,
    CiRed,
    SeatMissing,
    SeatPinned,
    SeatFamilyIsWriter,
    FindingOpen,
    GatePath,
    TierHigh,
    PlanKeyMismatch,
    PreflightMissing,
    StaleGreen,
}

impl Reason {
    /// Render the legacy wire spelling for each typed refusal reason.
    fn code(&self) -> &'static str {
        match self {
            Self::CiPending => "ci_pending",
            Self::HeadMoved => "head_moved",
            Self::CiRed => "ci_red",
            Self::SeatMissing => "seat_missing",
            Self::SeatPinned => "seat_pinned",
            Self::SeatFamilyIsWriter => "seat_family_is_writer",
            Self::FindingOpen => "finding_open",
            Self::GatePath => "gate_path",
            Self::TierHigh => "tier_high",
            Self::PlanKeyMismatch => "plan_key_mismatch",
            Self::PreflightMissing => "preflight_missing",
            Self::StaleGreen => "stale_green",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Decision<'a> {
    Go(&'a str),
    Refuse(Reason, &'static str),
}

use Decision::Refuse;
use Reason::*;

const INVALID_DETAIL: &str = "facts unavailable or invalid";
const INVALID: Decision<'static> = Refuse(CiPending, INVALID_DETAIL);
const PROTECTED: Decision<'static> = Refuse(GatePath, "protected or unverified changed path");
const NO_SEAT: Decision<'static> = Refuse(SeatMissing, "no independent accepting seat");
const STALE: Decision<'static> = Refuse(
    StaleGreen,
    "main production delta overlaps PR or is unknown",
);

/// Read exactly one facts file and print exactly one validated decision.
pub(super) fn run(args: &[String]) -> i32 {
    let response = guarded_response(args);
    let mut stdout = std::io::stdout().lock();
    if let Some((line, status)) = response {
        if writeln!(stdout, "{line}").is_ok() {
            return status;
        }
    } else {
        let _ = writeln!(stdout, "REFUSE {} {INVALID_DETAIL}", CiPending.code());
    }
    1
}

/// Catch command preparation panics while forwarding unrelated panics to the prior hook.
fn guarded_response(args: &[String]) -> Option<(String, i32)> {
    thread_local! {
        static QUIET: Cell<bool> = const { Cell::new(false) };
    }
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !QUIET.try_with(Cell::get).unwrap_or(false) {
                previous(info);
            }
        }));
    });
    QUIET.with(|quiet| {
        let previous = quiet.replace(true);
        let result = panic::catch_unwind(|| prepare_response(args));
        quiet.set(previous);
        match result {
            Ok(response) => Some(response),
            Err(payload) => {
                // A payload's destructor may panic. The command can report the refusal without it.
                std::mem::forget(payload);
                None
            }
        }
    })
}

/// Complete all decision work before publishing any output.
fn prepare_response(args: &[String]) -> (String, i32) {
    let facts = match args {
        [file] => read_facts(file).ok().and_then(|text| facts::decode(&text)),
        _ => None,
    };
    let result = facts.as_ref().map(|facts| {
        #[cfg(test)]
        unwinds::unwind_at(unwinds::UnwindSite::Policy);
        let policy = Policy::release(&facts["changed_paths"]);
        #[cfg(test)]
        unwinds::unwind_at(unwinds::UnwindSite::Decision);
        decide(facts, policy.as_ref())
    });
    #[cfg(test)]
    let result = tests::overridden_result(result);
    render(result, facts.as_ref().unwrap_or(&Value::Null))
}

/// Recheck printable detail and bind a GO to both exact heads at the output boundary.
fn render(result: Option<Decision<'_>>, facts: &Value) -> (String, i32) {
    #[cfg(test)]
    unwinds::unwind_at(unwinds::UnwindSite::Render);
    let (code, detail) = match result {
        Some(Decision::Go(head))
            if is_full_sha(head)
                && facts["head_sha_now"] == head
                && facts["head_sha_at_check"] == head =>
        {
            return (format!("GO {head}"), 0)
        }
        Some(Refuse(code, detail)) if !detail.is_empty() && is_printable(detail) => (code, detail),
        _ => (CiPending, INVALID_DETAIL),
    };
    (format!("REFUSE {} {detail}", code.code()), 1)
}

/// Evaluate stage-local facts in refusal order with the real offline seat profile.
fn decide<'a>(facts: &'a Value, policy: Option<&Policy>) -> Decision<'a> {
    if !facts::valid_shape(facts) {
        return INVALID;
    }
    let Some(head) = facts["head_sha_now"]
        .as_str()
        .filter(|head| is_full_sha(head) && facts["head_sha_at_check"] == *head)
    else {
        return Refuse(HeadMoved, "head changed or unverified");
    };
    if let Err(refusal) = check_ci(facts, policy, head) {
        return refusal;
    }
    let coverage: Coverage = offline_seat::coverage;
    #[cfg(test)]
    let coverage = tests::overridden_coverage(coverage);
    #[cfg(not(test))]
    let parse = offline_seat::parse_verdict;
    #[cfg(test)]
    let parse = unwinds::parse_verdict;
    if let Err(refusal) = check_seats(facts, parse, coverage) {
        return refusal;
    }
    let Some(paths) = paths(&facts["changed_paths"]).filter(|paths| {
        !paths.is_empty()
            && policy.is_some_and(|policy| paths.iter().all(|path| !policy.protects(path)))
    }) else {
        return PROTECTED;
    };
    if facts["tier"] != "standard" {
        return Refuse(TierHigh, "tier is not standard");
    }
    if !facts["item_key"]
        .as_str()
        .is_some_and(|key| plan_key(key) && facts["plan_key"] == key)
    {
        return Refuse(PlanKeyMismatch, "PLAN key absent or differs from item");
    }
    if facts["preflight_present"].as_bool() != Some(true) {
        return Refuse(PreflightMissing, "preflight record absent");
    }
    match self::paths(&facts["main_changed_production_paths"]) {
        Some(main) if main.is_disjoint(&paths) => Decision::Go(head),
        _ => STALE,
    }
}

/// Validate every record's shape before checking red, then bind the whole latest run to head.
fn check_ci(facts: &Value, policy: Option<&Policy>, head: &str) -> Result<(), Decision<'static>> {
    let checks =
        facts::checks(&facts["ci_checks"]).ok_or(Refuse(CiPending, "checks absent or invalid"))?;
    if checks.iter().any(|check| {
        check.head == head
            && check.status == "completed"
            && !matches!(check.conclusion, "success" | "skipped" | "")
    }) {
        return Err(Refuse(CiRed, "completed check is not green"));
    }
    let pending = || Refuse(CiPending, "checks incomplete or not bound to head");
    let required = strings(&facts["required_checks"]).ok_or_else(pending)?;
    let names: BTreeSet<_> = checks.iter().map(|check| check.name).collect();
    if required.is_empty()
        || !unique(&required)
        || names.len() != checks.len()
        || !policy.is_some_and(|policy| policy.required.iter().all(|name| required.contains(name)))
        || !required.iter().all(|name| names.contains(name))
        || checks.iter().any(|check| {
            !is_evidence_text(check.name)
                || check.head != head
                || check.status != "completed"
                || !matches!(check.conclusion, "success" | "skipped")
                || (required.contains(&check.name) && check.conclusion != "success")
        })
    {
        return Err(pending());
    }
    Ok(())
}

type Coverage = fn(&[&str], &[&str], usize, bool) -> Vec<String>;

/// Validate all seats before counting independent accepting families.
fn check_seats(
    facts: &Value,
    parse: fn(&str) -> Option<offline_seat::Verdict>,
    coverage: Coverage,
) -> Result<(), Decision<'static>> {
    let seats = facts::seats(&facts["seats"])
        .ok_or(Refuse(SeatMissing, "review seat absent or invalid"))?;
    if seats
        .iter()
        .any(|seat| seat["pinned"].as_bool() != Some(false))
    {
        return Err(Refuse(SeatPinned, "pinned or unverified seat"));
    }
    let invalid_family = || {
        Refuse(
            SeatFamilyIsWriter,
            "writer/seat families overlap or are unknown",
        )
    };
    let writers = strings(&facts["writer_families"]).ok_or_else(invalid_family)?;
    let families = seats
        .iter()
        .map(|seat| seat["family"].as_str())
        .collect::<Option<Vec<_>>>()
        .ok_or_else(invalid_family)?;
    if writers.is_empty()
        || !unique(&writers)
        || !writers
            .iter()
            .chain(&families)
            .all(|family| offline_seat::is_canonical_family(family))
        || families.iter().any(|family| writers.contains(family))
    {
        return Err(invalid_family());
    }
    if seats.iter().any(|seat| {
        !seat["open_findings"].as_array().is_some_and(|findings| {
            findings.len() <= 1 && findings.iter().all(|finding| finding == "LOW")
        })
    }) {
        return Err(Refuse(FindingOpen, "open blocking or unknown finding"));
    }
    let accepts = |seat: &Value| {
        seat["verdict"].as_str().is_some_and(|text| {
            parse(text).is_some_and(|verdict| {
                verdict.accepts() && offline_seat::lines(text).nth(verdict.line).is_some()
            })
        })
    };
    if !seats.iter().all(accepts)
        || !unique(&families)
        || !coverage(
            &writers,
            &families,
            pg_worker_core::review_split::review_seat_count(facts),
            false,
        )
        .is_empty()
    {
        return Err(NO_SEAT);
    }
    Ok(())
}

/// Normalize literal paths and reject evidence that aliases the same path.
fn paths(value: &Value) -> Option<BTreeSet<String>> {
    let literal = strings(value)?;
    let normalized = literal
        .iter()
        .map(|path| normalize_path(path))
        .collect::<Option<BTreeSet<_>>>()?;
    (normalized.len() == literal.len()).then_some(normalized)
}
