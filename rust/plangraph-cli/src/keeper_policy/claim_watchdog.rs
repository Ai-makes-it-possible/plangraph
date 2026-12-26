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
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const PENDING_BUDGET: Duration = Duration::from_secs(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(8);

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
    let mut pending_after = 0;
    let mut pending_budget = PENDING_BUDGET;
    let mut retry_pending = || {
        let start = Instant::now();
        let result = drain_pending(
            keeper,
            config,
            env,
            &mut pending_after,
            start + pending_budget,
        );
        pending_budget = pending_budget.saturating_sub(start.elapsed());
        delivery_failed(result)
    };
    let mut failed = false;
    if !shadow {
        failed |= retry_pending();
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
            if digest
                .idle_claims
                .iter()
                .any(|row| row.alert && row.action == "released")
            {
                failed |= retry_pending();
            }
            failed |= delivery_failed(deliver(
                config,
                env,
                digest
                    .idle_claims
                    .iter()
                    .filter(|row| row.alert && row.action != "released"),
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

/// Advance past refusals while reserving time for claim observations.
fn drain_pending(
    keeper: &impl Transport,
    config: &Path,
    env: &Env,
    after: &mut i64,
    end: Instant,
) -> Result<(), String> {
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
            break;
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
    if Instant::now() >= end {
        eprintln!("claim watchdog: pending delivery budget exhausted");
    }
    if failed {
        Err("pending claim notices remain for the next run".into())
    } else {
        Ok(())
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
    let _lock = crate::atomic::try_lock(&state).map_err(|_| "claim watchdog delivery is busy")?;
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
            let latest = Instant::now() + SEND_TIMEOUT;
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
