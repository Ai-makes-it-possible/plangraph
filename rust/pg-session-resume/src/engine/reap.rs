//! Idle reaping shares a lane lock with findings publication through the stop.

use super::{
    allowed, finish_pending, quiet_enough, refresh_claude_job, stop_session, Config, Quiet,
};
use crate::contract::{findings_rounds, lane_head, read_findings_pair};
use crate::deliver::lane_lock;
use crate::host::{log_launch_once, Host};
use crate::persist::repair_lane_copies;
use crate::record::{load_all, Record};
use std::time::Duration;

/// Scan the unconsumed rounds while the caller holds the lane lock.
fn may_reap(
    host: &mut dyn Host,
    cfg: &Config,
    rec: &Record,
    lane: &str,
    head: Result<&str, &str>,
) -> bool {
    let rounds = match findings_rounds(&cfg.pr_dir, lane) {
        Ok(rounds) => rounds,
        Err(why) => {
            skipped(host, rec, why);
            return false;
        }
    };
    let mut refused = None;
    for round in rounds.into_iter().filter(|n| *n > rec.resume_round()) {
        match head.and_then(|sha| read_findings_pair(&cfg.pr_dir, lane, round, sha)) {
            Ok(Some(_)) => {
                skipped(host, rec, "pending-findings");
                return false;
            }
            Ok(None) => {}
            Err(why) => refused = Some(why),
        }
    }
    if let Some(why) = refused {
        log_launch_once(host, rec, "findings-refused", &[("why", why)], "");
    }
    true
}

/// Persist one diagnostic for a reaper decision that keeps the session.
fn skipped(host: &mut dyn Host, rec: &Record, why: &str) {
    log_launch_once(
        host,
        rec,
        "stop-skipped",
        &[("reason", "idle"), ("why", why)],
        "",
    );
}

/// Stop live sessions outside the allowlist that are idle and have no eligible findings.
pub fn reap_idle(host: &mut dyn Host, cfg: &Config) -> u32 {
    let mut failures = finish_pending(host, cfg) + repair_lane_copies(host, cfg);
    let quiet = Quiet {
        secs: cfg.idle_s,
        unknown_is_quiet: false,
    };
    for mut rec in load_all(&cfg.launch_dir) {
        if rec.stopped() || allowed(cfg, &rec) {
            continue;
        }
        refresh_claude_job(host, &mut rec);
        if !quiet_enough(host, &rec, quiet) {
            continue;
        }
        let Some(lane) = rec.lane() else {
            skipped(host, &rec, "invalid-lane");
            continue;
        };
        // A host with no status directory still needs the stable publication lock.
        let lock = std::fs::create_dir_all(&cfg.pr_dir)
            .map_err(|_| "findings-lock-io")
            .and_then(|()| lane_lock(&cfg.pr_dir, &lane, Duration::ZERO));
        let _lock = match lock {
            Ok(lock) => lock,
            Err(why) => {
                skipped(host, &rec, why);
                continue;
            }
        };
        let head = lane_head(&cfg.pr_dir, &lane);
        if may_reap(host, cfg, &rec, &lane, head.as_deref().map_err(|why| *why)) {
            stop_session(
                host,
                cfg,
                &mut rec,
                ("idle", head.as_deref().ok(), quiet),
                &mut failures,
            );
        }
    }
    failures
}
