//! Call the native refresh and transactional close through the authenticated Keeper endpoint.
use super::{
    busy, deployment_text, part_text,
    preflight::{Manager, Waited},
    Env, SlowKeeper, Transport,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
    time::{Duration, Instant},
};

/// Send a scoped request, or explicitly rebuild the full index and seed its cursors.
pub(super) fn run(env: &Env, args: &[String]) -> i32 {
    let mut apply = true;
    let mut full = false;
    let mut scheduled = false;
    let mut since = BTreeMap::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dry-run" if apply => apply = false,
            "--full" if !full => full = true,
            "--scheduled" if !scheduled => scheduled = true,
            "--since" => {
                let Some((repo, cursor)) = args.next().and_then(|entry| entry.split_once('='))
                else {
                    return usage();
                };
                if repo.is_empty() || since.insert(repo, cursor).is_some() {
                    return usage();
                }
            }
            _ => return usage(),
        }
    }
    if (apply || full) && !since.is_empty() {
        return usage();
    }
    let seats = match super::require_seats(env) {
        Ok(seats) => seats,
        Err(error) => {
            eprintln!("merge-close: {error}");
            return 2;
        }
    };
    let mut request =
        json!({"refresh": {"full": full, "apply": apply, "since": since, "require_seats": seats}});
    // A dry run writes nothing, so it neither counts a skip nor starts the count over.
    let counter = busy::counter(env).filter(|_| apply);
    let begun = Instant::now();
    // The timer's apply waits for a refresh a restart started; a full rebuild and a preview do not.
    if apply && !full {
        let status = |max_time_secs| {
            SlowKeeper { env, max_time_secs }
                .call("close_merged_auto", Some(json!({"refresh": "status"})))
        };
        let waited = super::refresh_wait(env, super::SCHEDULED_REFRESH_WAIT).and_then(|limit| {
            super::preflight::wait(&status, &Manager, limit.min(super::PASS_BUDGET))
        });
        match waited {
            Ok(Waited::Go { typed }) => {
                if scheduled && typed {
                    request["refresh"]["scheduled"] = json!(true);
                }
            }
            Ok(Waited::Pending(secs)) => return skipped(secs, counter.as_deref(), scheduled),
            Err(error) => {
                eprintln!("merge-close: {error}");
                return 1;
            }
        }
    }
    let marked = request["refresh"]["scheduled"] == true;
    let waited = begun.elapsed().as_secs();
    let left = || match full {
        true => Duration::MAX,
        false => super::PASS_BUDGET.saturating_sub(begun.elapsed()),
    };
    let report = busy::retry(env, left, || {
        // A second try gets only what the first one left of the pass budget.
        let keeper = SlowKeeper {
            env,
            max_time_secs: close_limit(full, begun.elapsed()),
        };
        let report = keeper.call("close_merged_auto", Some(request.clone()))?;
        match report["scan"].as_str() {
            Some("ready") => Ok(report),
            Some("pending") if marked && not_started(&report) => Ok(report),
            Some("running") => Err(super::REFRESH_STILL_RUNNING.into()),
            Some("failed") if report["reason"] == super::PASS_RUNNING => {
                Err(super::PASS_RUNNING.into())
            }
            _ => Err(super::refresh::refresh_error("keeper-scope", &report)),
        }
    });
    match report {
        Ok(report) if report["scan"] == "pending" => skipped(waited, counter.as_deref(), scheduled),
        Ok(report) => {
            busy::ran(counter.as_deref());
            // A dry run keeps its reasons off the key list.
            if !apply {
                eprint!("{}", reasons(&report));
            }
            print!("{}", render(&report, apply));
            let partial = report["scan_errors"]
                .as_object()
                .is_some_and(|errors| !errors.is_empty());
            if !apply && partial {
                eprintln!("merge-close: a repository scan failed, the key list is incomplete");
                return 1;
            }
            0
        }
        // A timed-out apply may have committed pages, so only a pass that never started is skipped.
        Err(error) if busy::running(&error) => {
            busy::skip("merge-close", counter.as_deref(), &error)
        }
        Err(error) => {
            eprintln!("merge-close: {error}");
            1
        }
    }
}

/// Journal a tick that a running refresh took. It is no failure of the unit until the skip
/// counter of the scheduled unit reaches its limit. A hand run did not close, so it fails.
fn skipped(waited_secs: u64, counter: Option<&Path>, scheduled: bool) -> i32 {
    println!("refresh_pending\t{waited_secs}\tdisposition=skipped-refresh");
    if scheduled && counter.is_none() {
        return 0;
    }
    busy::skip("merge-close", counter, super::REFRESH_STILL_RUNNING)
}

/// The Keeper's complete answer for a refresh that was running before any page was applied.
fn not_started(report: &Value) -> bool {
    report["scan"] == "pending"
        && report["phase"] == "refresh"
        && report["reason"] == "merge_index_running"
        && report["generation"].as_u64().is_some_and(|one| one > 0)
        && report["apply_started"] == false
}

/// The request's time limit. A wait for a refresh comes out of the pass budget, so the request
/// ends before the unit's start timeout does.
fn close_limit(full: bool, waited: Duration) -> u32 {
    if full {
        return 1800;
    }
    // Never zero: curl reads that as no limit at all.
    super::PASS_BUDGET
        .saturating_sub(waited)
        .as_secs()
        .clamp(1, 360) as u32
}

/// Render the completed scan and its close results for the scheduled journal; a dry run renders
/// the keys an apply would close, one per line.
fn render(report: &Value, apply: bool) -> String {
    if !apply {
        let keys: BTreeSet<&str> = report["would_close"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["key"].as_str())
            .collect();
        return keys.iter().map(|key| format!("{key}\n")).collect();
    }
    let mut lines = String::new();
    if let Some(elapsed) = report["elapsed_seconds"].as_f64() {
        let _ = writeln!(
            lines,
            "refresh_ready\tstep=close\telapsed_seconds={elapsed:.3}\tbudget_seconds={}",
            report["budget_seconds"]
        );
    }
    for key in report["closed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let _ = writeln!(lines, "closed\t{key}");
    }
    lines + &portion(report) + &reasons(report)
}

/// One line of counts for a pass that stopped before the end of the list: what it closed,
/// what it refused per reason, what it skipped as unchanged and what it did not look at yet.
fn portion(report: &Value) -> String {
    let Some(portion) = report["portion"].as_object() else {
        return String::new();
    };
    let mut reasons = BTreeMap::<&str, usize>::new();
    for row in report["listed"].as_array().into_iter().flatten() {
        let reason = row["reason"].as_str().unwrap_or("?");
        *reasons
            .entry(reason.split_whitespace().next().unwrap_or("?"))
            .or_default() += 1;
    }
    let by_reason: Vec<String> = reasons
        .iter()
        .map(|(reason, count)| format!("{reason}={count}"))
        .collect();
    format!(
        "portion\tclosed={}\trefused={}\tskipped={}\tnot_yet_looked={}\tby_reason={}\n",
        portion["closed"],
        portion["refused"],
        portion["skipped"],
        portion["not_yet_looked"],
        by_reason.join(",")
    )
}

/// The rows a pass did not close, the duties it met and the count still open.
fn reasons(report: &Value) -> String {
    let mut lines = String::new();
    if report["held"] == true {
        lines.push_str(
            "The marker merge-close.off stands: the scheduled apply is stopped and this dry run \
             closed nothing.\n",
        );
    }
    for row in report["parts"].as_array().into_iter().flatten() {
        part_text(&mut lines, row);
    }
    for row in report["listed"].as_array().into_iter().flatten() {
        let _ = writeln!(
            lines,
            "listed\t{}\t{}",
            row["key"].as_str().unwrap_or("?"),
            row["reason"].as_str().unwrap_or("?")
        );
    }
    let mut not_live = BTreeSet::new();
    for row in report["would_close"].as_array().into_iter().flatten() {
        let key = row["key"].as_str().unwrap_or("?");
        for duty in row["deployment"]["duties"].as_array().into_iter().flatten() {
            let text = |field: &str| duty[field].as_str().unwrap_or("?").to_owned();
            let _ = writeln!(lines, "duty\t{key}\t{}:{}", text("host"), text("unit"));
            not_live.insert(key);
        }
    }
    let pending = report["deployment_pending"].as_array();
    for row in pending.into_iter().flatten() {
        deployment_text(&mut lines, row);
        not_live.insert(row["key"].as_str().unwrap_or("?"));
    }
    if pending.is_some() || !not_live.is_empty() {
        let _ = writeln!(lines, "merged-not-live\t{}", not_live.len());
    }
    for (repo, error) in report["scan_errors"].as_object().into_iter().flatten() {
        let _ = writeln!(
            lines,
            "scan-error\t{repo}\t{}",
            error.as_str().unwrap_or("?")
        );
    }
    let _ = writeln!(lines, "merged-not-done\t{}", report["merged_not_done"]);
    lines
}

fn usage() -> i32 {
    eprintln!(
        "usage: plangraph merge-close --keeper-scope [--scheduled] [--full] [--dry-run [--since REPO=COMMIT]]"
    );
    2
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    /// The unit stops after 420 s, so a long wait must shorten the request that follows it.
    #[test]
    fn a_wait_comes_out_of_the_request_limit() {
        let limit = |full, waited| super::close_limit(full, Duration::from_secs(waited));
        assert_eq!(limit(false, 0), 360);
        assert_eq!(limit(false, 150), 250);
        assert_eq!(limit(false, 900), 1);
        assert_eq!(limit(true, 0), 1800);
    }

    /// The dry run's output is the list to compare: the keys an apply closes and nothing else.
    #[test]
    fn scheduled_dry_run_prints_one_line_per_key_it_would_close() {
        let report = serde_json::json!({
            "would_close":[{"key":"demo:B"}, {"key":"demo:A"}],
            "listed":[{"key":"demo:C","reason":"fixture"}],
            "parts":[], "merged_not_done":3,
        });
        assert_eq!(super::render(&report, false), "demo:A\ndemo:B\n");
    }

    /// The overseer checks the list while the marker stands; the list itself stays keys only.
    #[test]
    fn a_dry_run_says_in_one_line_that_the_marker_stands() {
        let report = serde_json::json!({
            "held":true, "would_close":[{"key":"demo:A"}], "merged_not_done":1,
        });
        assert_eq!(super::render(&report, false), "demo:A\n");
        let said = super::reasons(&report);
        let held = said.lines().filter(|line| line.contains("merge-close.off"));
        assert_eq!(held.count(), 1, "{said}");
    }

    /// The scheduled journal reports the scan budget alongside partial deliveries.
    #[test]
    fn a_cut_pass_counts_closed_refused_per_reason_and_not_yet_looked() {
        let report = serde_json::json!({
            "portion": {"complete": false, "closed": 2, "refused": 3, "skipped": 1, "not_yet_looked": 40},
            "listed": [{"key": "demo:A", "reason": "open_dependency demo:B"},
                         {"key": "demo:C", "reason": "open_dependency demo:D"},
                         {"key": "demo:E", "reason": "merged_pr_missing"}],
            "merged_not_done": 43,
        });
        let text = super::render(&report, true);
        assert!(
            text.contains("portion\tclosed=2\trefused=3\tskipped=1\tnot_yet_looked=40\tby_reason=merged_pr_missing=1,open_dependency=2\n"),
            "{text}"
        );
    }

    /// The scheduled journal reports the scan budget alongside partial deliveries.
    #[test]
    fn scheduled_apply_reports_partial_deliveries() {
        let report = serde_json::json!({
            "parts":[{"key":"demo:PART","pr":17,"merge_sha":"part-merge"}],
            "merged_not_done":1,
            "elapsed_seconds": 1.25,
            "budget_seconds": 180,
        });
        assert_eq!(
            super::render(&report, true),
            "refresh_ready\tstep=close\telapsed_seconds=1.250\tbudget_seconds=180\n\
             merged-part\tdemo:PART\t17\tpart-merge\nmerged-not-done\t1\n"
        );
    }
}
