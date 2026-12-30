//! Inbox presentation and single-finding acknowledgement routing.
use super::clock::Clock;
use super::config::{self, Config, RegistryOwner};
use super::finding::{self, Finding};
use super::inbox::{self, read_json, Inbox, Store};
use super::runner::{self, runner_line};
use super::{checks, collect, load_config, options, USAGE};
use pg_worker_core::hosts::HostRegistry;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Render the CLI inbox and preserve the existing raw collection protocol.
pub(super) fn command(
    store: &Store,
    config_dir: &Path,
    env: &BTreeMap<String, String>,
    host: &str,
    args: &[String],
    clock: &dyn Clock,
) -> Result<(), String> {
    let role = options(
        args,
        &["--role", "--hosts"],
        &["--json", "--open", "--actionable", "--coverage"],
    )?;
    let target = role.get("--role").copied().unwrap_or("overseer");
    // Who answers: a caller on another host takes no reply that names a different one.
    let named = env
        .get("PLANGRAPH_HOST_NAME")
        .filter(|name| config::valid_id(name))
        .cloned()
        .or_else(|| {
            let registry = HostRegistry::load(&config_dir.join("hosts.json")).ok()?;
            // The canonical id: `self` may be an alias that no runner line can carry.
            Some(registry.self_host().id.clone())
        });
    let line = runner_line(store, clock, host, named.as_deref());
    let all_hosts = role.get("--hosts") == Some(&"all");
    let show_coverage = all_hosts && !role.contains_key("--json") && target == "overseer";
    let export_coverage = role.contains_key("--coverage");
    if export_coverage && (all_hosts || !role.contains_key("--json")) {
        return Err(USAGE.into());
    }
    let local_coverage = (show_coverage || export_coverage)
        .then(|| runner::feeder_comparison(store))
        .flatten()
        .filter(|_| line.starts_with("RUNNER OK"));
    println!("{line}");
    let targets = match role.get("--hosts").copied() {
        Some("all") => collect::targets(config_dir)?,
        None => Vec::new(),
        _ => return Err(USAGE.into()),
    };
    let remote = if all_hosts {
        collect::collect(
            store,
            target,
            clock.now(),
            &targets,
            if !role.contains_key("--json") {
                collect::remote_with_coverage
            } else {
                collect::remote
            },
        )?
    } else {
        Vec::new()
    };
    for report in &remote {
        println!("{}", report.line);
    }
    if show_coverage {
        for line in
            collect::feeder_coverage(config_dir, &remote, local_coverage.as_ref(), clock.now())
        {
            println!("{line}");
        }
    }
    let inbox = store.read()?;
    let now = clock.now();
    let mut rows = inbox_rows(&inbox, &remote, target, now);
    let open_only = role.contains_key("--open");
    let actionable = role.contains_key("--actionable");
    if role.contains_key("--json") {
        rows.retain(|row| inbox::visible(row, open_only, actionable));
        let json = if export_coverage {
            let config = load_config(env).ok();
            let rows: Vec<_> = rows
                .iter()
                .copied()
                .cloned()
                .map(|mut exported| {
                    let names = [Some(host), named.as_deref()];
                    if names
                        .into_iter()
                        .flatten()
                        .any(|name| pg_worker_core::hosts::same_name(name, &exported.host))
                    {
                        record_registry_owner(&mut exported, config.as_ref());
                    }
                    exported
                })
                .collect();
            serde_json::to_string(&rows)
        } else {
            serde_json::to_string(&rows)
        };
        println!("{}", json.map_err(|e| e.to_string())?);
        if let Some(evidence) = local_coverage.filter(|_| export_coverage) {
            println!("FEEDER-SHADOW {evidence}");
        }
    } else {
        let config = load_config(env).ok();
        let ownership = InboxOwnership::new(config.as_ref(), &targets, &remote);
        for line in inbox_text(rows, &ownership, now, open_only, actionable) {
            println!("{line}");
        }
    }
    Ok(())
}

/// Acknowledge the winning copy of an ID, including a newer copy collected from its emitter.
pub(super) fn acknowledge(
    store: &Store,
    (host, now): (&str, i64),
    id: &str,
    flags: &BTreeMap<&str, &str>,
    targets: impl FnOnce() -> Result<Vec<collect::Target>, String>,
    mut fetch: impl FnMut(&collect::Target, &str) -> Result<String, String>,
    send: impl FnOnce(&collect::Target, &str, &str, &BTreeMap<&str, &str>) -> Result<(), String>,
) -> Result<(), String> {
    let role = flags.get("--role").copied().unwrap_or("overseer");
    let inbox = store.read()?;
    let local = inbox.finding(id);
    let targets = match targets() {
        Ok(targets) => targets,
        Err(_) if local.is_some() => Vec::new(),
        Err(error) => return Err(error),
    };
    let cached = collect::cached_target(store, role, id, &targets)?;
    let target = if let Some(local) = local {
        if cached.is_none() && pg_worker_core::hosts::same_name(host, &local.host) {
            None
        } else {
            newer_emitter(store, role, local, cached, &targets, &mut fetch)?
        }
    } else {
        match cached {
            Some(target) => Some(target),
            None => collect::fresh_target(&targets, role, id, fetch)?,
        }
    };
    if let Some(target) = target {
        return send(target, role, id, flags);
    }
    store.edit(|inbox| {
        inbox.ack(
            id,
            role,
            now,
            flags.get("--item").copied(),
            flags.get("--lesson").copied(),
            flags.get("--fix").copied(),
        )
    })
}

/// Use a verified cached or fetched copy when it supersedes the local copy of the same cause.
fn newer_emitter<'a>(
    store: &Store,
    role: &str,
    local: &Finding,
    cached: Option<&'a collect::Target>,
    targets: &'a [collect::Target],
    fetch: &mut impl FnMut(&collect::Target, &str) -> Result<String, String>,
) -> Result<Option<&'a collect::Target>, String> {
    let newer = |rows: &[Finding]| -> Result<bool, String> {
        let Some(remote) = rows.iter().find(|row| row.id == local.id) else {
            return Ok(false);
        };
        if (&remote.host, &remote.check, &remote.key) != (&local.host, &local.check, &local.key) {
            return Err("finding ID appears in more than one cause".into());
        }
        Ok(inbox::newer_copy(remote, local))
    };
    if let Some(target) = cached {
        let path = store
            .root
            .join("collect")
            .join(role)
            .join(format!("{}.json", target.id));
        if let Ok(Some(rows)) = read_json::<Vec<Finding>>(&path) {
            if newer(&rows)? {
                return Ok(Some(target));
            }
        }
    }

    // A fresh report may have won the rollup even when its cache write failed.
    let mut emitter = None;
    for target in targets {
        if let Ok(report) =
            fetch(target, role).and_then(|text| collect::parse_remote(&text, target, role))
        {
            if newer(&report.findings)? && emitter.replace(target).is_some() {
                return Err("finding ID appears in more than one remote inbox".into());
            }
        }
    }
    Ok(emitter)
}

/// Join the local and collected role views without changing any finding IDs.
pub(super) fn inbox_rows<'a>(
    local: &'a Inbox,
    remote: &'a [collect::RemoteInbox],
    role: &str,
    now: i64,
) -> Vec<&'a Finding> {
    local
        .list(role, now)
        .into_iter()
        .chain(remote.iter().flat_map(|report| {
            report
                .findings
                .iter()
                .filter(|row| row.check != "oversight.stale" && row.to.iter().any(|to| to == role))
        }))
        .collect()
}

const REGISTRY_OWNER: &str = "_oversight_registry_owner";

/// Attach optional registry metadata to the exported copy of an emitting host's row.
pub(super) fn record_registry_owner(row: &mut Finding, config: Option<&Config>) {
    if let Some(evidence) = row.evidence.as_object_mut() {
        evidence.insert(
            REGISTRY_OWNER.into(),
            serde_json::json!(RegistryOwner::resolve(config, &row.check)),
        );
    }
}

pub(super) struct InboxOwnership<'a> {
    local: Option<&'a Config>,
    fleet: BTreeMap<String, BTreeMap<String, RegistryOwner>>,
    collected: HashMap<*const Finding, RegistryOwner>,
}

impl<'a> InboxOwnership<'a> {
    /// Accept a registry claim only from the collected host that owns the row's host label.
    pub(super) fn new(
        local: Option<&'a Config>,
        targets: &[collect::Target],
        reports: &'a [collect::RemoteInbox],
    ) -> Self {
        let mut fleet = BTreeMap::<_, BTreeMap<_, _>>::new();
        let mut collected = HashMap::new();
        for (target, report) in targets.iter().zip(reports) {
            let labels = std::iter::once(&target.id).chain(&target.aliases);
            for name in labels.clone() {
                fleet.entry(name.to_lowercase()).or_default();
            }
            for row in &report.findings {
                let verified = report.line.starts_with("RUNNER OK ")
                    && labels
                        .clone()
                        .any(|name| pg_worker_core::hosts::same_name(name, &row.host));
                let registry = if verified && row.evidence.get(REGISTRY_OWNER).is_some() {
                    let registry = RegistryOwner::reported(&row.evidence[REGISTRY_OWNER]);
                    fleet
                        .entry(row.host.to_lowercase())
                        .or_default()
                        .insert(row.check.clone(), registry.clone());
                    registry
                } else {
                    RegistryOwner::Unavailable
                };
                // The selected row retains its source even when its label is no longer an alias.
                collected.insert(std::ptr::from_ref(row), registry);
            }
        }
        Self {
            local,
            fleet,
            collected,
        }
    }

    /// Use the emitter's registry, or indicate that its metadata was unavailable.
    fn for_row(&self, row: &Finding) -> RegistryOwner {
        if let Some(source) = self.collected.get(&std::ptr::from_ref(row)) {
            return source.clone();
        }
        match self.fleet.get(&row.host.to_lowercase()) {
            Some(checks) => checks
                .get(&row.check)
                .cloned()
                .unwrap_or(RegistryOwner::Unavailable),
            None => RegistryOwner::resolve(self.local, &row.check),
        }
    }
}

/// Render the human view without replacing any persisted finding or acknowledgment.
pub(super) fn inbox_text(
    rows: Vec<&Finding>,
    ownership: &InboxOwnership<'_>,
    now: i64,
    open_only: bool,
    actionable: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    if ownership.local.is_none() {
        lines.push("OWNERSHIP unavailable for the local check registry".into());
    }
    for mut members in inbox::cause_groups(rows, open_only) {
        members.sort_unstable_by(|a, b| (a.last_seen, &a.id).cmp(&(b.last_seen, &b.id)));
        let incident = members
            .iter()
            .copied()
            .rev()
            .find_map(|row| inbox::incident_owner(&row.check, &row.evidence));
        members.retain(|row| inbox::visible(row, open_only, actionable));
        let Some(&row) = members.last() else {
            continue;
        };
        let (first, count, severity) = members.iter().fold(
            (row.first_seen, 0u64, row.severity),
            |(first, count, severity), member| {
                (
                    first.min(member.first_seen),
                    count.saturating_add(member.count),
                    severity.max(member.severity),
                )
            },
        );
        let age = now.saturating_sub(first.timestamp()).max(0);
        let mut line = format!(
            "{} {age} {} {} count={count} {}",
            severity.label(),
            row.id,
            row.check,
            row.status()
        );
        if row.is_open() {
            let registry = ownership.for_row(row);
            let (mapped_role, mapped_item) = registry.fields();
            let (owner, item) = match incident {
                Some(inbox::IncidentOwner::Current(item)) if item == mapped_item => {
                    (mapped_role, item)
                }
                Some(inbox::IncidentOwner::Current(item)) => ("unavailable", item),
                Some(inbox::IncidentOwner::Unavailable) if mapped_item == "unassigned" => {
                    ("unavailable", "unavailable")
                }
                _ => (mapped_role, mapped_item),
            };
            let first = first.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true);
            let host = finding::one_line(&row.host, 160);
            let mut ids: Vec<_> = members.iter().map(|row| row.id.as_str()).collect();
            ids.sort_unstable();
            let ids = ids.join(",");
            line.push_str(&format!(
                " host={host} first={first} owner={owner} item={item} ids={ids}"
            ));
        }
        if row.check == checks::ready::ID {
            // Keep the landing prompt on its own line in both human views.
            lines.push(row.summary.clone());
            if row.is_open() {
                lines.push(format!("  {line}"));
            }
        } else {
            lines.push(format!("{line} {}", row.summary));
        }
    }
    lines
}
