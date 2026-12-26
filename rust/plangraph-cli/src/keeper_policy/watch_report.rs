//! Judge the hourly watch report: count what was read and name what was not.
use super::merge_refresh::TIP_CHANGED;
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// The scan error that belongs to the whole scan and names no repository.
const WHOLE_SCAN: &str = "*";
/// The reason of a repository without an index that the scan gave no error for.
const NOT_WARM: &str = "merge_index_not_warm";

/// Drop the rows that no repository was read for, and say which repositories those are.
/// `warmed` names the repositories that have an index.
///
/// The caller refuses a report with `scan_errors` or `next_after`. A run that reached every item
/// and read a repository moves its errors to `scan_reasons`; any other keeps them in place, and
/// a run that read none has an error for each unread repository.
pub(super) fn judge(mut report: Value, warmed: &BTreeSet<String>) -> Result<Value, String> {
    let errors = report["scan_errors"]
        .as_object()
        .ok_or("missing scan errors")?
        .clone();
    let repos: BTreeSet<String> =
        serde_json::from_value(report["repos"].clone()).map_err(|_| "missing repositories")?;
    let mut unread: BTreeSet<String> = errors
        .iter()
        .filter(|(project, reason)| *project != WHOLE_SCAN && reason.as_str() != Some(TIP_CHANGED))
        .map(|(project, _)| project.clone())
        .chain(repos.difference(warmed).cloned())
        .collect();
    let mut listed = Vec::new();
    for row in report["listed"].as_array().ok_or("missing listed rows")? {
        let reason = row["reason"].as_str().ok_or("missing refusal reason")?;
        match unread_project(reason, |project| errors.get(project)?.as_str()) {
            Some(project) => {
                unread.insert(project.to_owned());
            }
            None => listed.push(row.clone()),
        }
    }
    let moved: BTreeSet<&String> = errors
        .keys()
        .filter(|project| *project != WHOLE_SCAN && !unread.contains(*project))
        .collect();
    let read: Vec<&String> = repos.difference(&unread).collect();
    let blind = read.is_empty() && !unread.is_empty();
    let count = listed.len()
        + report["would_close"]
            .as_array()
            .ok_or("missing close rows")?
            .len();
    report["moved_projects"] = json!(moved);
    report["repos"] = json!(read);
    report["unread_projects"] = json!(unread);
    report["listed"] = json!(listed);
    report["merged_not_done"] = json!(count);
    if blind {
        let mut kept = errors;
        for project in unread {
            kept.entry(project).or_insert_with(|| json!(NOT_WARM));
        }
        report["scan_errors"] = json!(kept);
    } else if report["next_after"].is_null() && !errors.contains_key(WHOLE_SCAN) {
        report["scan_reasons"] = json!(errors);
        report["scan_errors"] = json!({});
    }
    Ok(report)
}

/// The repository a row could not be judged for, from the reason the close loop writes.
fn unread_project<'a, 'e>(
    reason: &'a str,
    error: impl Fn(&str) -> Option<&'e str>,
) -> Option<&'a str> {
    let detail = reason.strip_prefix("evidence_unverified: ")?;
    if let Some(stale) = detail.strip_prefix("merge_index_stale: ") {
        return stale.split(": ").next();
    }
    let (cause, project) = detail.rsplit_once(": ")?;
    (cause.starts_with("merge_index_") || error(project) == Some(cause)).then_some(project)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn judged(report: Value, warmed: &[&str]) -> Value {
        judge(
            report,
            &warmed.iter().map(|name| (*name).to_owned()).collect(),
        )
        .unwrap()
    }

    fn row(key: &str, reason: &str) -> Value {
        json!({"key":key, "reason":reason})
    }

    /// Unread rows leave the count; every other refusal stays in it.
    #[test]
    fn unread_repositories_are_named_and_not_counted() {
        let report = json!({
            "repos":["cold","demo","fresh","old","plangraph"], "next_after":null,
            "would_close":[{"key":"plangraph:A"}],
            "scan_errors":{"old":"merged_default_ref_refresh_failed", "demo":TIP_CHANGED,
                           "bad":"merge_scan_failed: index:7"},
            "listed":[
                row("plangraph:B", "evidence_unverified: merge_index_not_warm: cold"),
                row("plangraph:C", "evidence_unverified: merge_scan_failed: index:7: bad"),
                row("plangraph:D", "evidence_unverified: merge_index_stale: fresh: offline: x"),
                row("plangraph:E", "evidence_unverified: merge_repo_ambiguous: demo, plangraph"),
                row("plangraph:F", "bad_state: merge close requires review_tier=high"),
                row("plangraph:G", "evidence_unverified: deploy_scan_not_warm"),
            ],
        });
        let judged = judged(report, &["demo", "old", "plangraph"]);
        assert_eq!(
            judged["unread_projects"],
            json!(["bad", "cold", "fresh", "old"])
        );
        assert_eq!(judged["moved_projects"], json!(["demo"]));
        assert_eq!(judged["repos"], json!(["demo", "plangraph"]));
        let keys: Vec<&str> = judged["listed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["key"].as_str().unwrap())
            .collect();
        assert_eq!(keys, ["plangraph:E", "plangraph:F", "plangraph:G"]);
        assert_eq!(judged["merged_not_done"], 4);
        assert_eq!(judged["scan_errors"], json!({}));
        assert_eq!(judged["scan_reasons"]["demo"], TIP_CHANGED);
    }

    /// Without the daemon's hold, a row refused for a moved branch is unread, not clean.
    #[test]
    fn a_row_refused_for_a_moved_branch_is_unread() {
        let report = json!({
            "repos":["demo"], "next_after":null, "would_close":[],
            "scan_errors":{"demo":TIP_CHANGED},
            "listed":[row("demo:A", "evidence_unverified: merge_index_tip_changed: demo")],
        });
        let judged = judged(report, &["demo"]);
        assert_eq!(judged["unread_projects"], json!(["demo"]));
        assert_eq!(judged["moved_projects"], json!([]));
        assert_eq!(judged["merged_not_done"], 0);
    }

    /// With no readable repository the run stays refused, with or without a scan error.
    #[test]
    fn a_run_that_read_no_repository_is_still_refused() {
        for errors in [
            json!({"demo":"merged_default_ref_refresh_failed"}),
            json!({}),
        ] {
            let report = json!({
                "repos":["demo"], "next_after":null, "would_close":[], "listed":[],
                "scan_errors":errors,
            });
            let judged = judged(report, &[]);
            assert!(judged["scan_errors"]["demo"].is_string(), "{judged}");
            assert!(judged["scan_reasons"].is_null(), "{judged}");
        }
    }

    /// An error of the whole scan names no repository and keeps the run refused.
    #[test]
    fn an_error_of_the_whole_scan_is_no_project_name() {
        for reason in [TIP_CHANGED, "merge_index_not_warm"] {
            let report = json!({
                "repos":["demo"], "next_after":null, "would_close":[], "listed":[],
                "scan_errors":{"*":reason},
            });
            let judged = judged(report, &["demo"]);
            assert_eq!(judged["unread_projects"], json!([]), "{judged}");
            assert_eq!(judged["moved_projects"], json!([]), "{judged}");
            assert_eq!(judged["scan_errors"]["*"], reason, "{judged}");
        }
    }

    /// A run that stopped early or read nothing keeps what makes the caller refuse it.
    #[test]
    fn an_unfinished_or_blind_run_is_still_refused() {
        for (next, errors) in [
            (json!("demo:A"), json!({})),
            (Value::Null, json!({"*":"merge_index_not_warm"})),
        ] {
            let report = json!({
                "repos":[], "next_after":next, "would_close":[], "listed":[],
                "scan_errors":errors,
            });
            let judged = judged(report, &[]);
            assert!(
                !judged["next_after"].is_null() || judged["scan_errors"] != json!({}),
                "{judged}"
            );
        }
    }
}
