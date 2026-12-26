//! `plangraph merge-close`: the keeper closes every item a merge into main names.
//!
//! The timer refreshes the merge index, then closes each open,
//! claimed or in-review item named by a `Plan-Item` trailer: no router, no decision id.
//! The job prints one line per closed item and one line per key the keeper refused or
//! flagged, with the reason, so routing sees every merged key that stayed open.
//! A timer runs it every ten minutes, and the batch land step calls [`run_once`].
use crate::feeder::{Env, SlowKeeper, Transport, KEEPER_TIMEOUT, MERGE_INDEX_EXPIRED};
use serde_json::json;
use std::time::{Duration, Instant};

mod busy;
mod daemon;
pub(crate) mod named;
mod preflight;
mod proposals;
mod refresh;
mod report;
mod scheduled;
mod watch;
pub use watch::{reconcile, reconcile_with};
pub mod undeployed;

use refresh::refresh_index;
use report::{deployment_text, part_text, ClosePass};
use scheduled::run_scheduled;
pub(crate) use scheduled::scheduled_pass;
pub use scheduled::{run_pass, run_scheduled_with};

/// Keep a bound on each keeper call, including a page of close results.
const MAX_TIME_SECS: u32 = 300;
const REFRESH_TIMEOUT: Duration = Duration::from_secs(95);
/// Leave a running generation for the continuation timer before Keeper's 180 s scan deadline.
pub(crate) const SCHEDULED_REFRESH_WAIT: Duration = Duration::from_secs(150);
const WAIT_SWITCH: &str = "PG_MERGE_CLOSE_REFRESH_WAIT_SECS";
const REFRESH_STILL_RUNNING: &str = "merge index refresh is still running";
/// The scoped keeper's failure reason when another pass holds the lock and nothing was applied.
pub(crate) const PASS_RUNNING: &str = "merge close pass already running";
/// Consecutive scheduled passes that end on a pending refresh before the unit warns on stderr (it still exits 0).
pub const PENDING_LIMIT: u32 = 3;
/// A pending pass is continued only while its scan can still be read inside the 300 s index age.
pub(crate) const CONTINUE_WINDOW_SECS: u64 = 240;
// Leave time for process overhead and logging before the service's 420 s timeout.
pub(crate) const PASS_BUDGET: Duration = Duration::from_secs(400);
const SWITCH: &str = "PG_MERGE_CLOSE_REQUIRE_SEATS";

/// What one run did, as the keeper reported it.
#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub text: String,
    pub merged_not_done: u64,
}

/// The refresh limit and shared deadline for one scheduled pass.
pub struct ScheduleTiming {
    refresh_timeout: Duration,
    deadline: Instant,
    resume: bool,
    rides_out_restarts: bool,
}

impl ScheduleTiming {
    pub fn new(refresh_timeout: Duration, budget: Duration) -> Self {
        Self {
            refresh_timeout,
            deadline: Instant::now() + budget,
            resume: false,
            rides_out_restarts: false,
        }
    }

    /// A timer's pass waits out a Keeper restart; a command somebody runs fails at once.
    pub(crate) fn riding_out_restarts(mut self) -> Self {
        self.rides_out_restarts = true;
        self
    }

    /// Continue a pending scan: reuse a fresh completed scan another caller already consumed.
    pub fn resuming(mut self) -> Self {
        self.resume = true;
        self
    }
}

/// How the keeper's index refresh ended inside its wait.
#[derive(Debug, PartialEq)]
pub enum Refresh {
    Ready,
    /// The refresh was running or interrupted by a restart when the wait ended.
    Pending {
        waited_secs: u64,
    },
}

/// What a scheduled pass ended with.
#[derive(Debug, PartialEq)]
pub enum Pass {
    Done(Outcome),
    Pending { waited_secs: u64 },
}

/// The `require_seats` switch: unset leaves the keeper's own `require_seats` setting in force
/// (the request omits the field, and the keeper-scope pass then demands seats); `1`, `true` or `on`
/// demands seats, `0`, `false` or `off` flags a missing seat instead.
pub fn require_seats(env: &Env) -> Result<Option<bool>, String> {
    match env
        .get(SWITCH)
        .map(|v| v.trim().to_ascii_lowercase())
        .as_deref()
    {
        None | Some("") => Ok(None),
        Some("1" | "true" | "on") => Ok(Some(true)),
        Some("0" | "false" | "off") => Ok(Some(false)),
        Some(_) => Err(format!("{SWITCH} must be 1/true/on or 0/false/off")),
    }
}

/// Close what is merged (`apply`) or only count it, through any keeper transport.
pub fn run_with(
    keeper: &dyn Transport,
    require_seats: Option<bool>,
    apply: bool,
    project: Option<&str>,
) -> Result<Outcome, String> {
    let mut pass = ClosePass::default();
    pass.collect(require_seats, apply, project, |body| {
        keeper.call("close_merged_auto", Some(body))
    })?;
    Ok(pass.finish(false))
}

/// The repositories the keeper's merged-on-default scan reads (`repos`, or `merge_scan` of its config).
pub fn repos_with(keeper: &dyn Transport) -> Result<Vec<String>, String> {
    let result = keeper.call("close_merged_auto", Some(json!({"repos_only": true})))?;
    result["repos"]
        .as_array()
        .ok_or("keeper reply has no repos list")?
        .iter()
        .map(|name| {
            name.as_str()
                .map(str::to_owned)
                .ok_or("keeper repo name is not text".to_owned())
        })
        .collect()
}

/// Read the timer's refresh wait, in whole seconds, with a caller-specific default.
pub(crate) fn refresh_wait(env: &Env, default: Duration) -> Result<Duration, String> {
    match env.get(WAIT_SWITCH).map(|v| v.trim()) {
        None | Some("") => Ok(default),
        Some(v) => v
            .parse::<u64>()
            .map(Duration::from_secs)
            .map_err(|_| format!("{WAIT_SWITCH} must be whole seconds")),
    }
}

/// The call the land step makes after a merge: the job with the configured switch.
pub fn run_once(env: &Env, project: Option<&str>) -> Result<Outcome, String> {
    run_scheduled(env, true, project, false)
}

/// `merge-close [--count | --repos | --deploy-status] [--project NAME]`.
/// The flags only report counts, repositories, or unproven deployments.
pub fn run(env: &Env, args: &[String]) -> i32 {
    if let [first, rest @ ..] = args {
        if first == "--undeployed" {
            return undeployed::run(env, rest);
        }
    }
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--key" | "--apply" | "--decision"))
    {
        return named::run(env, args);
    }
    if args
        .first()
        .is_some_and(|action| action == "--keeper-scope")
    {
        return daemon::run(env, &args[1..]);
    }
    let mut count = false;
    let mut repos = false;
    let mut deploy_status = false;
    let mut scheduled = false;
    let mut continuation = false;
    let mut state = None;
    let mut project = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--count" => count = true,
            "--repos" => repos = true,
            "--deploy-status" => deploy_status = true,
            "--scheduled" => scheduled = true,
            "--continue" => continuation = true,
            "--state" => match rest.next() {
                Some(path) => state = Some(std::path::PathBuf::from(path)),
                None => return usage(),
            },
            "--project" => match rest.next() {
                Some(name) => project = Some(name.as_str()),
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    if u8::from(count) + u8::from(repos) + u8::from(deploy_status) > 1 {
        return usage();
    }
    // The timer's mode owns the pending exit policy; the numeric and preview flags never see it.
    if scheduled {
        return match state {
            Some(state) if !(count || repos || deploy_status) => {
                crate::merge_close_unit::run_unit(env, &state, continuation, project)
            }
            _ => usage(),
        };
    }
    if continuation || state.is_some() {
        return usage();
    }
    if repos {
        let keeper = SlowKeeper {
            env,
            max_time_secs: MAX_TIME_SECS,
        };
        return match repos_with(&keeper) {
            Ok(names) => {
                names.iter().for_each(|name| println!("{name}"));
                0
            }
            Err(reason) => {
                eprintln!("merge-close: {reason}");
                1
            }
        };
    }
    let outcome = run_scheduled(env, !(count || deploy_status), project, deploy_status);
    match outcome {
        Ok(done) => {
            if count {
                println!("{}", done.merged_not_done);
            } else {
                print!("{}", done.text);
            }
            0
        }
        Err(reason) => {
            eprintln!("merge-close: {reason}");
            1
        }
    }
}

fn usage() -> i32 {
    eprintln!(
        "usage: plangraph merge-close [--count | --repos | --deploy-status] [--project NAME] | merge-close --scheduled --state PATH [--continue] [--project NAME] | merge-close (--dry-run | --apply) --key KEY [--key KEY] [--decision D-NNNN] | merge-close --undeployed --json [--project NAME] [--host NAME] [--unit NAME]"
    );
    2
}
