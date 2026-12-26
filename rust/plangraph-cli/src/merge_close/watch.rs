//! Reconcile completed merges into a bounded watcher proposal.
use super::{
    busy, proposals, refresh_index, refresh_wait, require_seats, Env, Refresh, SlowKeeper,
    Transport, KEEPER_TIMEOUT, MAX_TIME_SECS, PASS_BUDGET, REFRESH_STILL_RUNNING, REFRESH_TIMEOUT,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The proposal run's Keeper enforces the pass budget for both requests and replies.
struct BudgetKeeper<'a> {
    env: &'a Env,
    max_time_secs: u32,
    deadline: Instant,
}

impl BudgetKeeper<'_> {
    /// A request needs at least one whole second. Curl treats zero as unlimited.
    fn limit(&self, now: Instant) -> Option<u32> {
        let left = self.deadline.saturating_duration_since(now);
        let seconds = left.as_secs().min(u64::from(self.max_time_secs));
        (seconds > 0).then_some(seconds as u32)
    }
    /// Preserve transport errors received during the pass and reject every late reply.
    fn bounded_call(
        &self,
        request: impl FnOnce(u32, Instant) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let limit = self.limit(Instant::now()).ok_or(KEEPER_TIMEOUT)?;
        let result = request(limit, self.deadline);
        if Instant::now() >= self.deadline {
            return Err(KEEPER_TIMEOUT.into());
        }
        result
    }
}

impl Transport for BudgetKeeper<'_> {
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        self.bounded_call(|max_time_secs, deadline| {
            SlowKeeper {
                env: self.env,
                max_time_secs,
            }
            .call_before(verb, body, Some(deadline))
        })
    }
}

/// Persist one routing proposal batch from the keeper's watched dry run, or report a pending scan.
pub fn reconcile_with(
    keeper: &dyn Transport,
    control: &dyn Transport,
    seats: Option<bool>,
    state: &std::path::Path,
    refresh_timeout: Duration,
) -> Result<String, String> {
    reconcile_before(keeper, control, seats, state, refresh_timeout, None)
}

/// Publish a completed proposal only while the scheduled pass still owns its budget.
fn reconcile_before(
    keeper: &dyn Transport,
    control: &dyn Transport,
    seats: Option<bool>,
    state: &std::path::Path,
    refresh_timeout: Duration,
    deadline: Option<Instant>,
) -> Result<String, String> {
    // A timeout here showed no refresh and no restart. Name the step, so that it stays a failure:
    // only a timeout of the proposal request below is a skip.
    let refresh = refresh_index(control, refresh_timeout, false, true).map_err(|error| {
        if error == KEEPER_TIMEOUT {
            format!("merge index status: {error}")
        } else {
            error
        }
    })?;
    if let Refresh::Pending { waited_secs } = refresh {
        return Ok(format!(
            "refresh_pending\t{waited_secs}\tdisposition=skipped-refresh"
        ));
    }
    let mut request = json!({"apply": false, "watch": true});
    if let Some(required) = seats {
        request["require_seats"] = json!(required);
    }
    let report = keeper.call("close_merged_auto", Some(request))?;
    let count = report["merged_not_done"]
        .as_u64()
        .ok_or("missing merged count")?;
    let alert = report["alert"]
        .as_bool()
        .ok_or("missing watcher alert state")?;
    let batch = proposals::batch(&report, count, alert)?;
    let text = batch.to_string();
    let expired = std::cell::Cell::new(false);
    let check = || {
        if deadline.is_some_and(|end| Instant::now() >= end) {
            expired.set(true);
            Err(std::io::Error::from(std::io::ErrorKind::TimedOut))
        } else {
            Ok(())
        }
    };
    pg_worker_core::run::record_io::atomic_write_private_checked(state, text.as_bytes(), &check)
        .map_err(|err| {
            if expired.get() {
                KEEPER_TIMEOUT.into()
            } else {
                format!("write watcher state {}: {err}", state.display())
            }
        })?;
    Ok(format!("reconcile-merged\t{text}"))
}

/// Run the watcher and report a pending refresh without replacing its proposal file.
pub fn reconcile(env: &Env, args: &[String]) -> i32 {
    let [dry_run, flag, state] = args else {
        eprintln!("usage: plangraph reconcile-merged --dry-run --state PATH");
        return 2;
    };
    if dry_run != "--dry-run" || flag != "--state" {
        eprintln!("usage: plangraph reconcile-merged --dry-run --state PATH");
        return 2;
    }
    let deadline = Instant::now() + PASS_BUDGET;
    let left = || deadline.saturating_duration_since(Instant::now());
    let bounded = |max_time_secs| BudgetKeeper {
        env,
        max_time_secs,
        deadline,
    };
    let keeper = bounded(MAX_TIME_SECS);
    let control = bounded(10);
    let result = require_seats(env).and_then(|seats| {
        let wait = refresh_wait(env, REFRESH_TIMEOUT)?;
        busy::retry(env, left, || {
            reconcile_before(
                &keeper,
                &control,
                seats,
                state.as_ref(),
                wait.min(left()),
                Some(deadline),
            )
        })
    });
    let counter = busy::counter(env);
    match result {
        Ok(line) => {
            println!("{line}");
            match counter.as_deref() {
                Some(counter) if line.starts_with("refresh_pending") => {
                    busy::skip("reconcile-merged", Some(counter), REFRESH_STILL_RUNNING)
                }
                counter => {
                    busy::ran(counter);
                    0
                }
            }
        }
        // The proposal run applies nothing, so a busy keeper's timeout is safe to skip.
        Err(error) if busy::running(&error) || error == KEEPER_TIMEOUT => {
            busy::skip("reconcile-merged", counter.as_deref(), &error)
        }
        Err(error) => {
            eprintln!("reconcile-merged: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proposal_request_gets_no_more_than_the_budget_has_left() {
        let env = Env::new();
        let now = Instant::now();
        let limit = |left| {
            BudgetKeeper {
                env: &env,
                max_time_secs: MAX_TIME_SECS,
                deadline: now + Duration::from_secs(left),
            }
            .limit(now)
        };
        let limits = [limit(400), limit(70), limit(0)];
        assert_eq!(limits, [Some(MAX_TIME_SECS), Some(70), None]);
    }

    /// An environment without a Keeper: a request that started would fail in another way.
    #[test]
    fn a_proposal_request_does_not_start_once_the_budget_is_spent() {
        let env = Env::new();
        let spent = BudgetKeeper {
            env: &env,
            max_time_secs: MAX_TIME_SECS,
            deadline: Instant::now(),
        };
        let reply = spent.call("close_merged_auto", None);
        assert_eq!(reply, Err(KEEPER_TIMEOUT.into()));
    }

    /// A completed refresh with a subsecond proposal budget leaves the old watch file intact.
    #[test]
    fn subsecond_budget_starts_no_proposal_and_keeps_watcher_state() {
        struct Ready;
        impl Transport for Ready {
            fn call(&self, _: &str, body: Option<Value>) -> Result<Value, String> {
                assert!(body.unwrap()["refresh"].is_string());
                Ok(json!({"scan": "ready"}))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("watch.json");
        std::fs::write(&state, "previous").unwrap();
        let env = Env::new();
        let keeper = BudgetKeeper {
            env: &env,
            max_time_secs: 10,
            deadline: Instant::now() + Duration::from_millis(900),
        };
        let result = reconcile_with(&keeper, &Ready, None, &state, Duration::from_secs(5));
        assert_eq!(result, Err(KEEPER_TIMEOUT.into()));
        assert_eq!(std::fs::read_to_string(state).unwrap(), "previous");
    }
    /// A late reply cannot be accepted by the bounded transport or overwrite the proposal.
    #[test]
    fn late_reply_and_expired_publication_keep_watcher_state() {
        struct Reply;
        impl Transport for Reply {
            fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
                assert_eq!(verb, "close_merged_auto");
                if body.is_some_and(|body| body["refresh"].is_string()) {
                    return Ok(json!({"scan":"ready"}));
                }
                Ok(json!({"merged_not_done":0,"alert":false,"would_close":[],"listed":[]}))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("watch.json");
        std::fs::write(&state, "previous").unwrap();
        let env = Env::new();
        let keeper = BudgetKeeper {
            env: &env,
            max_time_secs: 10,
            deadline: Instant::now() + Duration::from_millis(1200),
        };
        let result = keeper.bounded_call(|_, end| {
            std::thread::sleep(end.saturating_duration_since(Instant::now()));
            Reply.call("close_merged_auto", None)
        });
        assert_eq!(result, Err(KEEPER_TIMEOUT.into()));
        let result = reconcile_before(
            &Reply,
            &Reply,
            None,
            &state,
            Duration::from_secs(5),
            Some(keeper.deadline),
        );
        assert_eq!(result, Err(KEEPER_TIMEOUT.into()));
        assert_eq!(std::fs::read_to_string(state).unwrap(), "previous");
    }
}
