//! Sample candidates for the existing seat launcher.
use super::live::{candidate, print_json};
use pg_worker_core::{
    admission::{ledger, live, Choice, Refusal, RunClass},
    host_probe::ProbeVolumes,
    hosts::HostRegistry,
    run::record_file::MAX_RECORD_BYTES,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const SERVED_LEGS_MAX_AGE_SECONDS: f64 = 3600.0;

#[derive(Deserialize)]
struct Request {
    role: String,
    local: Option<String>,
    local_refusal: Option<String>,
    remotes: Adapter,
    checkout: Option<PathBuf>,
    preview: bool,
    card: Value,
    remote_first: bool,
    local_memory: (u64, u64),
}

#[derive(Deserialize)]
struct Adapter {
    disk_refusal: Option<String>,
    memory_mb: u64,
    limits: Value,
    private_checkout: bool,
    rows: BTreeMap<String, Value>,
    held: BTreeMap<String, String>,
    leg: Option<String>,
}

impl Adapter {
    /// Check the compatibility health limits when cached general readiness is superseded.
    fn local_health_refusal(&self) -> Option<&str> {
        let minimum = self.limits["local_min_available_mb"]
            .as_f64()
            .unwrap_or(4096.0);
        if (self.memory_mb as f64) < minimum {
            return Some("local_min_available_mb");
        }
        let maximum = self.limits["local_max_swap_used_pct"]
            .as_f64()
            .unwrap_or(90.0);
        match local_swap_used_percent() {
            None => Some("local_swap_unavailable"),
            Some(percent) if percent > maximum => Some("local_max_swap_used_pct"),
            Some(_) => None,
        }
    }

    /// Keep launch refusals ahead of fresh leg evidence when offering a remote again.
    fn refusals(&self) -> BTreeMap<String, Option<String>> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |elapsed| elapsed.as_secs_f64());
        self.rows
            .iter()
            .map(|(host, row)| {
                let refusal = row["dispatch_refusal"]
                    .as_str()
                    .filter(|reason| !reason.is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.held.get(host).cloned())
                    .or_else(|| {
                        self.leg
                            .as_deref()
                            .and_then(|leg| unserved_leg(row, leg, now))
                    });
                (host.clone(), refusal)
            })
            .collect()
    }
}

/// Use the kernel's kB counters so the configured swap threshold keeps its precision.
fn local_swap_used_percent() -> Option<f64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let counter = |key| {
        meminfo
            .lines()
            .find_map(|line| line.strip_prefix(key))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    };
    let total = counter("SwapTotal:")?;
    let free = counter("SwapFree:")?;
    let used = total.checked_sub(free)?;
    Some(if total == 0 {
        0.0
    } else {
        100.0 * used as f64 / total as f64
    })
}

/// Read exact-leg refusals only while the seat's readiness sample is fresh.
fn unserved_leg(row: &Value, leg: &str, now: f64) -> Option<String> {
    let age = now - row["served_legs_checked_at"].as_f64()?;
    let sample = &row["served_legs"][leg];
    if !(0.0..SERVED_LEGS_MAX_AGE_SECONDS).contains(&age) || sample["served"] != false {
        return None;
    }
    let reason = sample["reason"]
        .as_str()
        .filter(|reason| !reason.is_empty())
        .unwrap_or("unknown");
    Some(format!("leg_not_served: {leg} ({reason})"))
}

fn repository_identity(path: &str) -> PathBuf {
    let path = Path::new(path);
    let path = path
        .strip_prefix("~")
        .ok()
        .and_then(|relative| std::env::home_dir().map(|home| home.join(relative)))
        .unwrap_or_else(|| path.to_owned());
    let mut git = pg_worker_core::workspace_resolver::git_command(&path);
    let common = pg_worker_core::host_command::output(
        git.args(["rev-parse", "--path-format=absolute", "--git-common-dir"]),
        Duration::from_secs(2),
    )
    .ok();
    let common = common
        .as_deref()
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(str::trim)
        .filter(|common| !common.is_empty());
    let path = common.map_or(path.clone(), |common| path.join(common));
    path.canonicalize()
        .or_else(|_| std::path::absolute(&path))
        .unwrap_or(path)
}

/// Translate an origin repository to the checkout the registered worker starts in.
fn registered_checkout<'a>(
    source: Option<&str>,
    default: Option<&'a str>,
    public: &Value,
    checkout: impl Fn(&str) -> Option<&'a str>,
) -> Option<&'a str> {
    let Some(source) = source else { return default };
    let source = repository_identity(source);
    public.as_object()?.iter().find_map(|(id, root)| {
        (source == repository_identity(root.as_str()?))
            .then(|| checkout(id))
            .flatten()
    })
}

/// Supply the registered route to the existing Python SSH transport.
pub(crate) fn dispatch_checkout(request: &Value) -> Value {
    let host = &request[0];
    json!(registered_checkout(
        request[1].as_str(),
        host["repo"].as_str(),
        &host["public_repo_ids"],
        |id| host["repos"][id].as_str(),
    ))
}

/// Return the chosen host and the reasons used by the existing launch and queue paths.
pub(super) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let [state, registry] = args else {
        return Err("usage: pg-spawnd place --live --seat STATE REGISTRY".into());
    };
    let request: Request = serde_json::from_reader(io::stdin().lock().take(MAX_RECORD_BYTES + 1))
        .map_err(|_| "invalid seat placement request")?;
    let home = std::env::home_dir().ok_or("missing home for placement profile lookup")?;
    let registry_path = Path::new(registry);
    let choice = live::registry_at(registry_path, &home)
        .and_then(|registry| choose(Path::new(state), &request, &registry, registry_path));
    let result = match choice {
        Ok(choice) => {
            let wait = request.card["run_kind"] == "native-codex"
                && choice
                    .refusals
                    .iter()
                    .any(|row| row.reason == "no_writer_place");
            let reason = if choice.host.is_some() {
                choice.reason
            } else {
                choice
                    .refusals
                    .iter()
                    .fold(choice.reason, |mut reason, row| {
                        use std::fmt::Write as _;
                        let _ = write!(reason, "; {}: {}", row.host, row.reason);
                        reason
                    })
            };
            json!({"host": choice.host, "reason": reason, "free_mb": choice.free_mb,
                "wait_for_writer_place": wait})
        }
        Err(error) => json!({"host": null, "reason": format!("placement_unavailable: {error}"),
            "free_mb": null}),
    };
    let target = result["host"]
        .as_str()
        .filter(|host| Some(*host) != request.local.as_deref());
    let mut reason = result["reason"].as_str().unwrap_or_default().to_owned();
    if target.is_none() && request.remotes.private_checkout {
        reason.push_str("; explicit cwd cannot be placed: repository is not public");
    }
    let decision = json!({"host": target, "reason": reason});
    let wait = result["wait_for_writer_place"] == true;
    // The adapter also records placement for every live decision.
    print_json(out, &json!([decision, result, wait, true]))
}

/// Generic cached readiness does not override local admission and live probes.
fn local_refusal(request: &Request) -> Option<&str> {
    let adapter = &request.remotes;
    match request.local_refusal.as_deref() {
        Some(
            "local readiness failed"
            | "local readiness stale"
            | "local readiness missing or malformed",
        ) => adapter
            .disk_refusal
            .as_deref()
            .filter(|reason| !reason.is_empty())
            .or_else(|| {
                if request.remote_first {
                    adapter.local_health_refusal()
                } else {
                    None
                }
            }),
        refusal => refusal,
    }
}

/// Apply static route restrictions and check only fresh resource and writer readings.
fn choose(
    state: &Path,
    request: &Request,
    registry: &HostRegistry,
    registry_path: &Path,
) -> Result<Choice, String> {
    let workspace = request.role == "review"
        && (request.card["review_workspace"] == true
            || request.card["repository_review_required"] == true
                && !request.card["diff_ref"].is_null());
    let class = match request.role.as_str() {
        "implement" | "check" => RunClass::Writer,
        "review" if workspace => RunClass::ReviewerBuild,
        "review" => RunClass::Reviewer,
        "research" => RunClass::Research,
        "orchestrate" => RunClass::SessionOrchestrate,
        _ => return Err("unknown seat placement role".into()),
    };
    let local = registry.self_host();
    if Some(local.id.as_str()) != request.local.as_deref() {
        return Err("seat placement origin does not match the local registry".into());
    }
    let remotes = request.remotes.refusals();
    if remotes.keys().any(|id| registry.resolve(id).is_none()) {
        return Err("unknown seat placement candidate".into());
    }
    let mut candidates = Vec::new();
    let mut denied = Vec::new();
    for host in &registry.hosts {
        let is_local = host.id == local.id;
        let refusal = if is_local {
            local_refusal(request)
        } else if let Some(refusal) = remotes.get(&host.id) {
            refusal.as_deref()
        } else {
            continue;
        };
        let refusal = refusal.or_else(|| {
            (workspace && (host.orchestration_only || host.inventory_only()))
                .then_some("review workspace requires a registered worker host")
        });
        if let Some(reason) = refusal {
            denied.push(Refusal {
                host: host.id.clone(),
                reason: reason.into(),
            });
        } else {
            let mut entry = candidate(host);
            entry.last_resort = request.remote_first && is_local;
            candidates.push(entry);
        }
    }
    let fleet = live::Fleet::new(state, registry, &candidates);
    let source = [
        request.card["diff_ref"]["repo"].as_str(),
        request.card["repo"].as_str(),
        request.checkout.as_deref().and_then(Path::to_str),
    ]
    .into_iter()
    .flatten()
    .find(|repo| !repo.is_empty());
    let mut input = fleet
        .read_with_volumes(
            |index| {
                let host = candidates[index].host;
                if host.id == local.id {
                    return request
                        .checkout
                        .as_deref()
                        .map_or(ProbeVolumes::Configured, ProbeVolumes::Checkout);
                }
                if source.is_none() {
                    return ProbeVolumes::SeatWorkRoot;
                }
                registered_checkout(
                    source,
                    None,
                    &request.remotes.limits["public_repo_ids"],
                    |id| host.repo(id).map(|repo| repo.root.as_str()),
                )
                .or_else(|| {
                    host.repo("plangraph")
                        .map(|repo| repo.worktrees_root.as_str())
                })
                .map_or(ProbeVolumes::Configured, |path| {
                    ProbeVolumes::Checkout(Path::new(path))
                })
            },
            |id, volumes| live::local_probe(id, volumes, registry_path),
        )
        .map_err(|e| e.to_string())?
        .request(class);
    for reading in &mut input.hosts {
        reading.defer_work_disk =
            source.is_none() && reading.host != local.id && reading.work_free_bytes.is_none();
        // The registry's local ramp may cover a controller's last-resort work.
        if request.remote_first
            && reading.host == local.id
            && !local.inventory_only()
            && matches!(
                class,
                RunClass::Writer | RunClass::Reviewer | RunClass::Research
            )
            && reading.probe_error.is_none()
        {
            let (ramp, floor) = request.local_memory;
            reading.ramp_mb = reading
                .ramp_mb
                .or((ramp > 0).then_some(ramp))
                .or_else(|| local.warmup.ramp_mb.values().copied().max());
            reading.mem_floor_mb = reading.mem_floor_mb.max(floor);
            reading.placement_open = reading.ramp_mb.is_some();
        }
        if request.card["run_kind"] == "native-codex" && reading.placement_open {
            let refusal = match (reading.writer_places, reading.writers_running) {
                (Some(places), Some(running)) if running < places => None,
                (Some(0), _) | (Some(_), Some(_)) => Some("no_writer_place"),
                _ => Some("unknown: live writer occupancy or place limit"),
            };
            if let Some(reason) = refusal {
                reading.placement_open = false;
                reading.writer_occupancy_refusal = Some(reason.into());
            }
        }
    }
    let mut choice = if request.preview {
        ledger::preview(state, &mut input)
    } else {
        let observation =
            if std::env::var("PLANGRAPH_PLACED_HOST").as_deref() == Ok(local.id.as_str()) {
                live::Observation::TargetRecheck
            } else {
                live::Observation::Start
            };
        live::observe(state, &mut input, observation)
    }
    .map_err(|e| e.to_string())?;
    choice.refusals.extend(denied);
    Ok(choice)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The seat adapter keeps dispatch refusals and bypasses only general cached readiness.
    #[test]
    fn adapter_refusal_precedence() {
        let request: Request = serde_json::from_value(json!([
            "implement", "origin", "local readiness stale",
            ["disk refused", 6000, {}, false,
                {"remote": {"dispatch_refusal": "target refused"}},
                {"remote": "earlier lane refusal"}, "selected-leg"],
            null, false, {}, true, [1024, 1024]
        ]))
        .unwrap();
        assert_eq!(local_refusal(&request), Some("disk refused"));
        assert_eq!(
            request.remotes.refusals()["remote"].as_deref(),
            Some("target refused")
        );
        let row = json!({
            "served_legs_checked_at": 10.0,
            "served_legs": {"selected-leg": {"served": false, "reason": "model unavailable"}}
        });
        assert_eq!(
            unserved_leg(&row, "selected-leg", 20.0).as_deref(),
            Some("leg_not_served: selected-leg (model unavailable)")
        );
        assert_eq!(unserved_leg(&row, "selected-leg", 3610.0), None);
    }
}
