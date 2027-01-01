//! Run both the existing dependency check and the Keeper's live-lease watchdog.
use crate::feeder::{Env, SlowKeeper, Transport};
use pg_worker_core::run::record_io::atomic_write_private;
use serde::Deserialize;
use serde_json::json;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

mod delivery;

const PENDING_BUDGET: Duration = Duration::from_secs(20);
const PENDING_EXHAUSTED: &str =
    "pending delivery budget exhausted with notices left for the next run";

#[derive(Deserialize)]
struct Digest {
    idle_claims: Vec<Idle>,
    next_after: Option<String>,
}

#[derive(Deserialize)]
struct Idle {
    key: String,
    epoch: Option<i64>,
    holder: Option<String>,
    last_work: Option<i64>,
    idle_hours: Option<f64>,
    action: String,
    alert: bool,
}

#[derive(Deserialize)]
struct Pending {
    pending: Vec<Notice>,
}

#[derive(Deserialize)]
struct Notice {
    id: i64,
    notice: Idle,
}

/// The scheduled entry point retains independent reporting and exit status for both checks.
pub(super) fn run(args: &[String]) -> i32 {
    let (config, shadow) = match args {
        [flag, config] if flag == "--config" => (Path::new(config), false),
        [flag, config, shadow] if flag == "--config" && shadow == "--shadow" => {
            (Path::new(config), true)
        }
        _ => {
            eprintln!("usage: plangraph keeper-policy claim-watchdog --config PATH [--shadow]");
            return 2;
        }
    };
    let python = std::env::var_os("PG_KEEPER_PYTHON").unwrap_or_else(|| "python3".into());
    let mut critical = Command::new(python);
    critical
        .args(["-m", "plangraph.keeper.crit_path_stall", "--config"])
        .arg(config);
    if shadow {
        critical.arg("--dry-run");
    }
    let critical = critical.status().is_ok_and(|status| status.success());
    if !critical {
        eprintln!("claim watchdog: critical-path check failed");
    }
    let env: Env = std::env::vars().collect();
    let keeper = SlowKeeper {
        env: &env,
        max_time_secs: 60,
    };
    let live = scan(&keeper, config, &env, shadow);
    if let Err(error) = &live {
        eprintln!("claim watchdog: live-lease check failed: {error}");
    }
    i32::from(!critical || live.is_err())
}

/// Retry pending notices within a shared budget and deliver alerts as each scan page arrives.
pub(super) fn scan(
    keeper: &impl Transport,
    config: &Path,
    env: &Env,
    shadow: bool,
) -> Result<(), String> {
    let mut after = String::new();
    let mut failed = false;
    let mut pending = None;
    if !shadow {
        match PendingPass::open(config) {
            Ok(mut pass) => {
                failed |= pass.retry(keeper, config, env, true);
                pending = Some(pass);
            }
            Err(error) => failed |= delivery_failed(Err(error)),
        }
    }
    loop {
        let mut body = json!({"shadow":shadow});
        if !after.is_empty() {
            body["after"] = json!(after);
        }
        let digest: Digest = serde_json::from_value(keeper.call("claim_watchdog", Some(body))?)
            .map_err(|_| "invalid live-lease digest")?;
        render(&digest);
        if !shadow {
            let alerts = digest.idle_claims.iter().filter(|row| row.alert);
            if let Some(pass) = pending
                .as_mut()
                .filter(|_| alerts.clone().any(|row| row.action == "released"))
            {
                failed |= pass.retry(keeper, config, env, false);
            }
            failed |= delivery_failed(delivery::idle(
                config,
                env,
                alerts.filter(|row| row.action != "released"),
            ));
        }
        failed |= digest.idle_claims.iter().any(|row| {
            matches!(
                row.action.as_str(),
                "work_unreadable" | "hold_unreadable" | "check_failed"
            )
        });
        let Some(next) = digest.next_after else { break };
        if next <= after {
            return Err("claim watchdog cursor did not advance".into());
        }
        after = next;
    }
    if failed {
        Err("one or more claim observations or deliveries failed".into())
    } else {
        Ok(())
    }
}

/// A scheduled pass shares its delivery time and resumes after the last completed attempt.
struct PendingPass {
    cursor: PathBuf,
    _lock: File,
    after: i64,
    remaining: Duration,
}

impl PendingPass {
    /// Restore the queue position and serialize its updates across scheduled invocations.
    fn open(config: &Path) -> Result<Self, String> {
        let cursor = config.with_file_name("claim-watchdog-pending.json");
        let lock = crate::atomic::lock_for(&cursor, Duration::ZERO)
            .map_err(|_| "claim watchdog pending cursor is busy or inaccessible")?;
        let after = match fs::read(&cursor) {
            Ok(bytes) => serde_json::from_slice::<i64>(&bytes)
                .ok()
                .filter(|&id| id >= 0)
                .unwrap_or(0),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(_) => return Err("claim watchdog pending cursor is unreadable".into()),
        };
        Ok(Self {
            cursor,
            _lock: lock,
            after,
            remaining: PENDING_BUDGET,
        })
    }

    /// Spend the remaining delivery time and save rotation progress for the next run.
    fn retry(&mut self, keeper: &impl Transport, config: &Path, env: &Env, wrap: bool) -> bool {
        self.retry_with(keeper, wrap, |notice, end| {
            let delivery = delivery::Locked::open(config, true)?;
            Ok(delivery_failed(delivery.send(
                env,
                std::iter::once(notice),
                Some(end),
            )))
        })
    }

    /// A resumed pass visits the newer notices first and then covers the earlier range once.
    fn retry_with(
        &mut self,
        keeper: &impl Transport,
        wrap: bool,
        mut send: impl FnMut(&Idle, Instant) -> Result<bool, String>,
    ) -> bool {
        if self.remaining.is_zero() {
            return delivery_failed(Err(PENDING_EXHAUSTED.into()));
        }
        let start = Instant::now();
        let end = start + self.remaining;
        let resume = self.after;
        let mut result = drain_pending(keeper, &mut self.after, i64::MAX, end, &mut send);
        if let (true, Ok(failed)) = (wrap && resume > 0, result.as_ref()) {
            let mut earlier = 0;
            result = drain_pending(keeper, &mut earlier, resume, end, &mut send)
                .map(|wrapped_failed| *failed | wrapped_failed);
            if result.is_err() {
                self.after = earlier;
            }
        }
        let next = if result.is_ok() { 0 } else { self.after };
        let saved = atomic_write_private(&self.cursor, next.to_string().as_bytes())
            .map_err(|_| "cannot save claim watchdog pending cursor".into());
        self.remaining = self.remaining.saturating_sub(start.elapsed());
        let failed = result.unwrap_or_else(|error| delivery_failed(Err(error)));
        delivery_failed(saved) | failed
    }
}

/// Visit one range, advancing past completed attempts and stopping on interruption.
fn drain_pending(
    keeper: &impl Transport,
    after: &mut i64,
    through: i64,
    end: Instant,
    send: &mut impl FnMut(&Idle, Instant) -> Result<bool, String>,
) -> Result<bool, String> {
    let mut failed = false;
    'pages: while Instant::now() < end {
        let reply = keeper.call_before(
            "claim_watchdog",
            Some(json!({"delivery":{"pending_after":*after}})),
            Some(end),
        )?;
        let page: Pending =
            serde_json::from_value(reply).map_err(|_| "invalid pending claim notices")?;
        if page.pending.is_empty() {
            return Ok(failed);
        }
        for Notice { id, notice } in page.pending {
            if id > through {
                return Ok(failed);
            }
            if Instant::now() >= end {
                break 'pages;
            }
            if id <= *after || !notice.alert || notice.action != "released" {
                return Err("invalid pending claim notice identity".into());
            }
            let refused = send(&notice, end)? || delivery_failed(acknowledge(keeper, id, end));
            if refused && Instant::now() >= end {
                return Err(PENDING_EXHAUSTED.into());
            }
            *after = id;
            failed |= refused;
            if id == through {
                return Ok(failed);
            }
        }
    }
    Err(PENDING_EXHAUSTED.into())
}

/// Acknowledge an accepted notice within the same deadline as its delivery.
fn acknowledge(keeper: &impl Transport, id: i64, end: Instant) -> Result<(), String> {
    let reply = keeper.call_before(
        "claim_watchdog",
        Some(json!({"delivery":{"accepted":id}})),
        Some(end),
    )?;
    if reply["accepted"] == id {
        Ok(())
    } else {
        Err("invalid claim notice acknowledgement".into())
    }
}

/// Log a failed delivery or acknowledgement and let the current scan continue.
fn delivery_failed(result: Result<(), String>) -> bool {
    if let Err(error) = result {
        eprintln!("claim watchdog: {error}");
        true
    } else {
        false
    }
}

/// Render shadow and live actions regardless of delivery.
fn render(digest: &Digest) {
    println!(
        "{}",
        json!({"claim_watchdog":"scan","idle_claims":digest.idle_claims.len()})
    );
    for row in &digest.idle_claims {
        println!(
            "{}",
            json!({"claim_watchdog":row.action,"key":row.key,"epoch":row.epoch,
            "holder":row.holder,"idle_hours":row.idle_hours})
        );
    }
}

/// An expired delivery pass reports incomplete work before attempting any request.
#[test]
fn claim_activity_watchdog_expired_pending_budget_fails_before_a_send() {
    let env = Env::new();
    let transport = SlowKeeper {
        env: &env,
        max_time_secs: 60,
    };
    let mut after = 3;
    let result = drain_pending(
        &transport,
        &mut after,
        i64::MAX,
        Instant::now(),
        &mut |_, _| panic!("expired pass attempted a send"),
    );
    assert_eq!(result, Err(PENDING_EXHAUSTED.into()));
    assert_eq!(after, 3);
}

/// The later drain spends the shared budget without advancing past an interrupted send.
#[test]
fn claim_activity_watchdog_keeps_the_cursor_when_a_send_uses_the_remaining_budget() {
    use std::cell::Cell;

    struct Keeper {
        polls: Cell<usize>,
    }

    impl Transport for Keeper {
        /// Start with an empty queue and return a notice on the next drain.
        fn call(
            &self,
            verb: &str,
            body: Option<serde_json::Value>,
        ) -> Result<serde_json::Value, String> {
            assert_eq!(verb, "claim_watchdog");
            assert_eq!(body.unwrap(), json!({"delivery":{"pending_after":3}}));
            let polls = self.polls.get();
            self.polls.set(polls + 1);
            match polls {
                0 => Ok(json!({"pending":[]})),
                1 => Ok(json!({"pending":[{"id":4,"notice":{
                    "key":"demo:NEW","action":"released","alert":true
                }}]})),
                _ => panic!("unexpected pending request"),
            }
        }
    }

    let root = tempfile::tempdir().unwrap();
    let mut pass = PendingPass::open(&root.path().join("keeper.json")).unwrap();
    pass.after = 3;
    let budget = Duration::from_millis(400);
    pass.remaining = budget;
    let keeper = Keeper {
        polls: Cell::new(0),
    };
    assert!(!pass.retry_with(&keeper, false, |_, _| panic!("empty pass attempted a send")));
    assert!(pass.remaining < budget);

    let mut attempted = false;
    assert!(pass.retry_with(&keeper, false, |notice, end| {
        assert_eq!(notice.key, "demo:NEW");
        attempted = true;
        std::thread::sleep(end.saturating_duration_since(Instant::now()));
        Ok(true)
    }));
    assert!(attempted);
    assert_eq!(fs::read_to_string(&pass.cursor).unwrap(), "3");
    assert!(pass.retry_with(&keeper, false, |_, _| panic!(
        "expired pass attempted a send"
    )));
    assert_eq!(keeper.polls.get(), 2);
}
