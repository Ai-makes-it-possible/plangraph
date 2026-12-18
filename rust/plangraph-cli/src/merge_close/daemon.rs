//! Call the native refresh and transactional close through the authenticated Keeper endpoint.
use super::{deployment_text, Env, SlowKeeper, Transport};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fmt::Write as _};

/// Send a scoped request, or explicitly rebuild the full index and seed its cursors.
pub(super) fn run(env: &Env, args: &[String]) -> i32 {
    let mut apply = true;
    let mut full = false;
    let mut since = BTreeMap::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dry-run" if apply => apply = false,
            "--full" if !full => full = true,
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
    let request =
        json!({"refresh": {"full": full, "apply": apply, "since": since, "require_seats": seats}});
    let keeper = SlowKeeper {
        env,
        max_time_secs: if full { 1800 } else { 360 },
    };
    let report = keeper.call("close_merged_auto", Some(request));
    match report {
        Ok(report) if report["scan"] == "ready" => {
            render(&report, apply);
            0
        }
        Ok(report) => {
            eprintln!(
                "merge-close: {}",
                report["reason"]
                    .as_str()
                    .unwrap_or("Keeper did not complete native merge refresh")
            );
            1
        }
        Err(error) => {
            eprintln!("merge-close: {error}");
            1
        }
    }
}

fn render(report: &Value, apply: bool) {
    if !apply {
        println!("{report}");
        return;
    }
    let mut lines = String::new();
    for key in report["closed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let _ = writeln!(lines, "closed\t{key}");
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
    print!("{lines}");
}

fn usage() -> i32 {
    eprintln!(
        "usage: plangraph merge-close --keeper-scope [--full] [--dry-run [--since REPO=COMMIT]]"
    );
    2
}
