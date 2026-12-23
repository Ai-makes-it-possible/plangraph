//! Call the native refresh and transactional close through the authenticated Keeper endpoint.
use super::{deployment_text, part_text, preflight::Waited, Env, SlowKeeper, Transport};
use crate::deploy_manifest::systemd::HostSystemctl;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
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
    let begun = Instant::now();
    // The timer's apply waits for a refresh a restart started; a full rebuild and a preview do not.
    if apply && !full {
        let status = |max_time_secs| {
            SlowKeeper { env, max_time_secs }
                .call("close_merged_auto", Some(json!({"refresh": "status"})))
        };
        let waited = super::refresh_wait(env, super::SCHEDULED_REFRESH_WAIT).and_then(|limit| {
            super::preflight::wait(&status, &HostSystemctl, limit.min(super::PASS_BUDGET))
        });
        match waited {
            Ok(Waited::Go { typed }) => {
                if scheduled && typed {
                    request["refresh"]["scheduled"] = json!(true);
                }
            }
            Ok(Waited::Pending(secs)) => return skipped(secs),
            Err(error) => {
                eprintln!("merge-close: {error}");
                return 1;
            }
        }
    }
    let keeper = SlowKeeper {
        env,
        max_time_secs: close_limit(full, begun.elapsed()),
    };
    let marked = request["refresh"]["scheduled"] == true;
    let waited = begun.elapsed().as_secs();
    let report = keeper.call("close_merged_auto", Some(request));
    match report {
        Ok(report) if report["scan"] == "ready" => {
            print!("{}", render(&report, apply));
            0
        }
        Ok(report) if marked && not_started(&report) => skipped(waited),
        Ok(report) => {
            eprintln!(
                "merge-close: {}",
                super::refresh::refresh_error("keeper-scope", &report)
            );
            1
        }
        Err(error) => {
            eprintln!("merge-close: {error}");
            1
        }
    }
}

/// Journal a tick that a running refresh took, which is no failure of the unit.
fn skipped(waited_secs: u64) -> i32 {
    println!("refresh_pending\t{waited_secs}\tdisposition=skipped-refresh");
    0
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

/// Render the completed scan and its close results for the scheduled journal.
fn render(report: &Value, apply: bool) -> String {
    if !apply {
        return format!("{report}\n");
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
        let lanes = &report["closed_lanes"][key];
        super::lane_text::write(&mut lines, &json!({"key": key, "lanes": lanes}));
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
    if let Some(rows) = report["deployment_pending"].as_array() {
        for row in rows {
            deployment_text(&mut lines, row);
        }
        let _ = writeln!(lines, "merged-not-live\t{}", rows.len());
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

    /// A scheduled close names each lane of a closed item with the class the Keeper read.
    #[test]
    fn scheduled_apply_names_the_lanes_of_a_closed_item() {
        let report = serde_json::json!({
            "closed":["demo:A"], "merged_not_done":0,
            "closed_lanes":{"demo:A":[{"ref":"lane/a","class":"superseded"}]},
        });
        assert_eq!(
            super::render(&report, true),
            "closed\tdemo:A\nlane\tdemo:A\tlane/a\tsuperseded\nmerged-not-done\t0\n"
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
