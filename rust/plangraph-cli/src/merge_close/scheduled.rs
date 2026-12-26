//! Refresh the merge index and consume the completed project pages within the pass deadline.
use super::{
    refresh_index, require_seats, ClosePass, Env, Outcome, Pass, Refresh, ScheduleTiming,
    SlowKeeper, Transport, MAX_TIME_SECS, MERGE_INDEX_EXPIRED, PASS_BUDGET, REFRESH_STILL_RUNNING,
    REFRESH_TIMEOUT,
};
use crate::feeder::request_limit;
use serde_json::{json, Value};
use std::{
    fmt::Write as _,
    time::{Duration, Instant},
};

struct DeadlineKeeper<'a> {
    keeper: SlowKeeper<'a>,
    deadline: Instant,
}

impl Transport for DeadlineKeeper<'_> {
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        self.call_with(Instant::now(), |keeper| keeper.call(verb, body))
    }
}

impl DeadlineKeeper<'_> {
    fn call_with(
        &self,
        now: Instant,
        request: impl FnOnce(SlowKeeper<'_>) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let max_time_secs = request_limit(self.deadline, now, self.keeper.max_time_secs)
            .ok_or(MERGE_INDEX_EXPIRED)?;
        let result = request(SlowKeeper {
            env: self.keeper.env,
            max_time_secs,
        });
        match result {
            Err(_)
                if self.deadline.saturating_duration_since(now)
                    <= Duration::from_secs(u64::from(max_time_secs))
                    && Instant::now() >= self.deadline =>
            {
                Err(MERGE_INDEX_EXPIRED.into())
            }
            result => result,
        }
    }
}

pub(super) fn run_scheduled(
    env: &Env,
    apply: bool,
    project: Option<&str>,
    deployment_only: bool,
) -> Result<Outcome, String> {
    let timing = ScheduleTiming::new(REFRESH_TIMEOUT, PASS_BUDGET);
    match scheduled_pass(
        env,
        apply,
        project,
        deployment_only,
        timing,
        &mut |_| Ok(()),
    )? {
        Pass::Done(outcome) => Ok(outcome),
        Pass::Pending { .. } => Err(REFRESH_STILL_RUNNING.into()),
    }
}

pub(crate) fn scheduled_pass(
    env: &Env,
    apply: bool,
    project: Option<&str>,
    deployment_only: bool,
    timing: ScheduleTiming,
    on_refresh: &mut dyn FnMut(&Refresh) -> Result<(), String>,
) -> Result<Pass, String> {
    let seats = require_seats(env)?;
    let deadline = timing.deadline;
    let transport = |max_time_secs| DeadlineKeeper {
        keeper: SlowKeeper { env, max_time_secs },
        deadline,
    };
    run_pass(
        &transport(MAX_TIME_SECS),
        &transport(10),
        seats,
        apply,
        project,
        deployment_only,
        timing,
        on_refresh,
    )
}

/// Run the scheduled refresh and paged close using the supplied keeper transports; a refresh
/// still running at its wait is the error `merge index refresh is still running`.
pub fn run_scheduled_with(
    keeper: &dyn Transport,
    control: &dyn Transport,
    seats: Option<bool>,
    apply: bool,
    project: Option<&str>,
    deployment_only: bool,
    timing: ScheduleTiming,
) -> Result<Outcome, String> {
    match run_pass(
        keeper,
        control,
        seats,
        apply,
        project,
        deployment_only,
        timing,
        &mut |_| Ok(()),
    )? {
        Pass::Done(outcome) => Ok(outcome),
        Pass::Pending { .. } => Err(REFRESH_STILL_RUNNING.into()),
    }
}

/// The scheduled pass. `on_refresh` sees the first refresh outcome before any page is read, so
/// the caller commits its pending streak before a close can be interrupted.
#[allow(clippy::too_many_arguments)]
pub fn run_pass(
    keeper: &dyn Transport,
    control: &dyn Transport,
    seats: Option<bool>,
    apply: bool,
    project: Option<&str>,
    deployment_only: bool,
    timing: ScheduleTiming,
    on_refresh: &mut dyn FnMut(&Refresh) -> Result<(), String>,
) -> Result<Pass, String> {
    let ScheduleTiming {
        refresh_timeout,
        deadline,
        resume,
        rides_out_restarts,
    } = timing;
    let first = refresh_index(control, refresh_timeout, resume, rides_out_restarts)?;
    on_refresh(&first)?;
    if let Refresh::Pending { waited_secs } = first {
        return Ok(Pass::Pending { waited_secs });
    }
    let mut pass = ClosePass {
        deployment_count: Some(0),
        ..ClosePass::default()
    };
    let projects_reply;
    let projects = if let Some(project) = project {
        vec![project]
    } else {
        projects_reply = control.call("close_merged_auto", Some(json!({"refresh": "projects"})))?;
        projects_reply["projects"]
            .as_array()
            .ok_or("keeper reply has no project list")?
            .iter()
            .map(|project| project.as_str().ok_or("keeper project name is not text"))
            .collect::<Result<_, _>>()?
    };
    for (index, project) in projects.iter().enumerate() {
        let result = pass.collect(seats, apply, Some(project), |body| {
            let call = || {
                if Instant::now() >= deadline {
                    return Err(MERGE_INDEX_EXPIRED.into());
                }
                keeper.call("close_merged_auto", Some(body.clone()))
            };
            match call() {
                Err(error) if apply && merge_index_expired(&error) && Instant::now() < deadline => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    // Only the first refresh of a pass counts toward the pending streak: a
                    // refresh that is still running here keeps the expiry the pass reports.
                    match refresh_index(control, refresh_timeout.min(remaining), false, false)? {
                        Refresh::Ready => call(),
                        Refresh::Pending { .. } => Err(error),
                    }
                }
                result => result,
            }
        });
        if let Err(error) = result {
            if !apply || !pass.closed_any || !merge_index_expired(&error) {
                return Err(error);
            }
            let remaining = projects.len() - index;
            let _ = writeln!(
                pass.text,
                "continue\t{remaining} projects remaining\t{error}"
            );
            break;
        }
    }
    if !apply && !pass.scan_errors.is_empty() {
        return Err(format!("incomplete merge scan: {:?}", pass.scan_errors));
    }
    Ok(Pass::Done(pass.finish(deployment_only)))
}

/// Classify local expiry and the Keeper's expiry refusal with its HTTP diagnostic.
fn merge_index_expired(error: &str) -> bool {
    error.split_whitespace().next() == Some(MERGE_INDEX_EXPIRED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_keeper_caps_the_timeout_passed_to_the_request() {
        let env = Env::new();
        let now = Instant::now();
        for (request_limit, remaining, expected) in [
            (10, Duration::from_secs(5), 5),
            (10, Duration::from_secs(400), 10),
            (MAX_TIME_SECS, Duration::from_secs(5), 5),
            (MAX_TIME_SECS, Duration::from_millis(1), 1),
        ] {
            let transport = DeadlineKeeper {
                keeper: SlowKeeper {
                    env: &env,
                    max_time_secs: request_limit,
                },
                deadline: now + remaining,
            };
            let reply = transport.call_with(now, |keeper| {
                assert_eq!(keeper.max_time_secs, expected);
                Ok(json!({"merged_not_done": 0}))
            });
            assert_eq!(reply, Ok(json!({"merged_not_done": 0})));
        }
    }

    #[test]
    fn deadline_keeper_does_not_call_the_request_at_the_deadline() {
        let env = Env::new();
        let deadline = Instant::now();
        let transport = DeadlineKeeper {
            keeper: SlowKeeper {
                env: &env,
                max_time_secs: MAX_TIME_SECS,
            },
            deadline,
        };
        let reply = transport.call_with(deadline, |_| panic!("request started at the deadline"));
        assert_eq!(reply, Err(MERGE_INDEX_EXPIRED.into()));
    }
}
