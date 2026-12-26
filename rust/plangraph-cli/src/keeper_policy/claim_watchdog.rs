//! Run both the existing dependency check and the Keeper's live-lease watchdog.
use crate::feeder::{Env, SlowKeeper, Transport};
use pg_worker_core::{
    bus_receipt::receipt_id, host_command::capture_with_environment_until,
    run::record_io::atomic_write_private,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const PENDING_BUDGET: Duration = Duration::from_secs(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(8);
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
                failed |= pass.retry(keeper, config, env);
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
                failed |= pass.retry(keeper, config, env);
            }
            failed |= delivery_failed(deliver(
                config,
                env,
                alerts.filter(|row| row.action != "released"),
                None,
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

/// A scheduled pass shares its remaining delivery time and resumes after its last attempt.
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
                .ok_or("invalid claim watchdog pending cursor")?,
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
    fn retry(&mut self, keeper: &impl Transport, config: &Path, env: &Env) -> bool {
        if self.remaining.is_zero() {
            return delivery_failed(Err(PENDING_EXHAUSTED.into()));
        }
        let start = Instant::now();
        let result = drain_pending(keeper, config, env, &mut self.after, start + self.remaining);
        // At the end of the queue, begin the next scheduled pass with the oldest outstanding notice.
        let next = if result.is_ok() { 0 } else { self.after };
        let saved = atomic_write_private(&self.cursor, next.to_string().as_bytes())
            .map_err(|_| "cannot save claim watchdog pending cursor".into());
        self.remaining = self.remaining.saturating_sub(start.elapsed());
        let failed = result.unwrap_or_else(|error| delivery_failed(Err(error)));
        delivery_failed(saved) | failed
    }
}

/// Advance past failed sends and stop with a failure if the pass cannot reach the end.
fn drain_pending(
    keeper: &impl Transport,
    config: &Path,
    env: &Env,
    after: &mut i64,
    end: Instant,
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
            if Instant::now() >= end {
                break 'pages;
            }
            if id <= *after || !notice.alert || notice.action != "released" {
                return Err("invalid pending claim notice identity".into());
            }
            *after = id;
            if delivery_failed(deliver(config, env, std::iter::once(&notice), Some(end))) {
                failed = true;
                continue;
            }
            let result = keeper.call_before(
                "claim_watchdog",
                Some(json!({"delivery":{"accepted":id}})),
                Some(end),
            );
            failed |= delivery_failed(result.and_then(|reply| {
                if reply["accepted"] == id {
                    Ok(())
                } else {
                    Err("invalid claim notice acknowledgement".into())
                }
            }));
        }
    }
    Err(PENDING_EXHAUSTED.into())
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

#[derive(Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Delivery(String, i64, i64, String, #[serde(default)] bool);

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

/// Send each alert within its recipient timeout and persist each successful dispatch.
fn deliver<'a>(
    config: &Path,
    env: &Env,
    rows: impl Iterator<Item = &'a Idle>,
    deadline: Option<Instant>,
) -> Result<(), String> {
    let mut rows = rows.peekable();
    if rows.peek().is_none() {
        return Ok(());
    }
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .ok_or("HOME is unset")?;
    let bus = crate::fleet_client::path(&home, env)?;
    let state = config.with_file_name("claim-watchdog.json");
    let _lock = match deadline {
        Some(_) => crate::atomic::lock_for(&state, Duration::ZERO),
        None => crate::atomic::try_lock(&state),
    }
    .map_err(|_| "claim watchdog delivery is busy")?;
    let mut delivered: BTreeSet<Delivery> = match fs::read(&state) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|_| "invalid claim watchdog delivery state")?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
        Err(_) => return Err("claim watchdog delivery state is unreadable".into()),
    };
    let mut refused = Vec::new();
    for row in rows {
        let observed = row.last_work.ok_or("missing claim work timestamp")?;
        let last_work =
            chrono::DateTime::from_timestamp(observed, 0).ok_or("invalid claim work timestamp")?;
        let epoch = row.epoch.ok_or("missing claim epoch")?;
        let holder = row.holder.as_deref().ok_or("missing claim holder")?;
        let released = row.action == "released";
        let (kind, text) = if released {
            (
                "claim_watchdog_release",
                format!(
                    "{} epoch {epoch} was released after {:.2}h idle despite renewal",
                    row.key,
                    row.idle_hours.ok_or("missing claim idle hours")?
                ),
            )
        } else {
            (
                "claim_watchdog",
                format!(
                    "{} epoch {epoch} has renewed without work since {}",
                    row.key,
                    last_work.to_rfc3339()
                ),
            )
        };
        for recipient in BTreeSet::from(["routing", holder]) {
            let entry = Delivery(
                row.key.clone(),
                epoch,
                observed,
                recipient.to_owned(),
                released,
            );
            if delivered.contains(&entry) {
                continue;
            }
            let identity = serde_json::to_vec(&(kind, (&row.key, epoch, observed, recipient)))
                .map_err(|_| "invalid claim alert identity")?;
            let digest = format!("{:x}", Sha256::digest(identity));
            let now = Instant::now();
            if deadline.is_some_and(|end| now >= end) {
                return Err("pending delivery budget exhausted before send".into());
            }
            let latest = now + SEND_TIMEOUT;
            let result = capture_with_environment_until(
                Command::new(&bus).args([
                    "send",
                    "--msg-id",
                    &digest[..32],
                    "--",
                    recipient,
                    &text,
                ]),
                deadline.map_or(latest, |end| end.min(latest)),
            );
            let accepted = result.ok().is_some_and(|output| {
                let text = String::from_utf8_lossy(&output.stdout);
                output.status.success()
                    && (receipt_id(&text).is_some()
                        || text.split_whitespace().next() == Some("queued"))
            });
            if !accepted {
                refused.push(format!("{} to {recipient}", row.key));
                continue;
            }
            delivered.retain(|old| old.0 != row.key || old.3 != recipient || old.4 != released);
            delivered.insert(entry);
            let bytes = serde_json::to_vec(&delivered)
                .map_err(|_| "cannot encode claim watchdog delivery")?;
            atomic_write_private(&state, &bytes)
                .map_err(|_| "cannot save claim watchdog delivery")?;
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(format!("could not deliver {}", refused.join(", ")))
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
        Path::new("unused"),
        &Env::new(),
        &mut after,
        Instant::now(),
    );
    assert_eq!(result, Err(PENDING_EXHAUSTED.into()));
    assert_eq!(after, 3);
}
