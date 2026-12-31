//! Inbox presentation with source-aware reconciliation.
use super::clock::Clock;
use super::config::{Config, RegistryOwner};
use super::finding::{self, Finding};
use super::inbox::{self, Inbox, SourceAuthority, Store};
use super::inbox_ack::{inspection, stored_here, Opening};
use super::runner::{self, runner_line};
use super::{checks, collect, explicit_host_label, load_config, options, USAGE};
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
        &["--role", "--hosts", "--page-after"],
        &[
            "--json",
            "--open",
            "--actionable",
            "--coverage",
            "--reconcile",
        ],
    )?;
    let target = role.get("--role").copied().unwrap_or("overseer");
    if !super::config::valid_id(target) {
        return Err("invalid inbox role".into());
    }
    let registered = collect::inventory_self(config_dir);
    let advertised =
        explicit_host_label(env).or_else(|| registered.as_ref().map(|local| local.id.as_str()));
    let line = runner_line(store, clock, host, advertised);
    let local = registered.unwrap_or_else(|| collect::standalone_target(host));
    let all_hosts = role.get("--hosts") == Some(&"all");
    let show_coverage = all_hosts && !role.contains_key("--json") && target == "overseer";
    let export_coverage = role.contains_key("--coverage");
    let reconcile = role.contains_key("--reconcile");
    let after = role.get("--page-after").copied();
    if (export_coverage || reconcile) && (all_hosts || !role.contains_key("--json")) {
        return Err(USAGE.into());
    }
    if after.is_some_and(|cursor| {
        !reconcile
            || (cursor != collect::pages::SNAPSHOT_FIRST
                && !collect::pages::snapshot_cursor(cursor)
                && !super::config::valid_id(cursor))
            || role.contains_key("--open")
            || role.contains_key("--actionable")
    }) {
        return Err(USAGE.into());
    }
    let local_coverage = (show_coverage || export_coverage)
        .then(|| runner::feeder_comparison(store))
        .flatten()
        .filter(|_| line.starts_with("RUNNER OK"));
    println!("{line}");
    if let Some(after) = after.filter(|after| collect::pages::snapshot_cursor(after)) {
        let (json, next) = collect::pages::next_page(store, target, after)?;
        println!("{json}");
        if let Some(next) = next {
            println!("{}{next}", collect::pages::NEXT);
        }
        return Ok(());
    }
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
    let config = (!role.contains_key("--json"))
        .then(|| load_config(env).ok())
        .flatten();
    let ownership = InboxOwnership::new(config.as_ref(), &local, &targets, &remote);
    if all_hosts {
        rows = inbox::reconcile_copies(rows, |row| ownership.authority(row));
    }
    let inspected: Vec<_> = rows
        .iter()
        .copied()
        .filter_map(|row| {
            let verified = ownership
                .collected
                .get(&std::ptr::from_ref(row))
                .is_some_and(|(source, _, _)| *source == SourceAuthority::Current);
            let printed =
                role.contains_key("--json") || row.check != checks::ready::ID || row.is_open();
            if verified
                && printed
                && inbox::reportable(row)
                && inbox::visible(row, open_only, actionable)
            {
                targets
                    .iter()
                    .find(|emitter| emitter.answers_to(&row.host))
                    .map(|emitter| (emitter, row))
            } else {
                None
            }
        })
        .collect();
    if role.contains_key("--json") {
        rows.retain(|row| {
            (reconcile || inbox::reportable(row)) && inbox::visible(row, open_only, actionable)
        });
        let exported;
        let rows = if export_coverage {
            let config = load_config(env).ok();
            exported = rows
                .iter()
                .copied()
                .cloned()
                .map(|mut exported| {
                    if local.answers_to(&exported.host) {
                        record_registry_owner(&mut exported, config.as_ref());
                    }
                    exported
                })
                .collect::<Vec<_>>();
            exported.iter().collect()
        } else {
            rows
        };
        let (json, next) = if after == Some(collect::pages::SNAPSHOT_FIRST) {
            collect::pages::first_page(store, target, rows)?
        } else if let Some(after) = after {
            collect::pages::legacy_page(rows, after)?
        } else {
            (
                serde_json::to_string(&rows).map_err(|e| e.to_string())?,
                None,
            )
        };
        println!("{json}");
        if let Some(evidence) = local_coverage.filter(|_| export_coverage) {
            println!("FEEDER-SHADOW {evidence}");
        }
        if let Some(next) = next {
            println!("{}{next}", collect::pages::NEXT);
        }
    } else {
        for line in inbox_text(rows, &ownership, now, open_only, actionable) {
            println!("{line}");
        }
    }
    if all_hosts {
        if let Err(error) = inspection::save(store, target, inspected.into_iter()) {
            eprintln!("oversight: cannot record inspected openings: {error}");
        }
    }
    Ok(())
}

/// Join the local and collected role views without changing any finding IDs.
pub(super) fn inbox_rows<'a>(
    local: &'a Inbox,
    remote: &'a [collect::RemoteInbox],
    role: &str,
    now: i64,
) -> Vec<&'a Finding> {
    local
        .role_rows(role, now, true)
        .into_iter()
        .chain(remote.iter().flat_map(|report| {
            report
                .rows()
                .map(|(row, _)| row)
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
    local_host: &'a collect::Target,
    fleet: BTreeMap<String, BTreeMap<String, RegistryOwner>>,
    collected: HashMap<*const Finding, (SourceAuthority, RegistryOwner, &'a str)>,
}

impl<'a> InboxOwnership<'a> {
    /// Accept a registry claim only from the collected host that owns the row's host label.
    pub(super) fn new(
        local: Option<&'a Config>,
        local_host: &'a collect::Target,
        targets: &[collect::Target],
        reports: &'a [collect::RemoteInbox],
    ) -> Self {
        let mut fleet = BTreeMap::<_, BTreeMap<_, _>>::new();
        let mut collected = HashMap::new();
        for report in reports {
            let target = targets.iter().find(|target| target.id == report.source);
            for (row, current) in report.rows() {
                let emitter = target.is_some_and(|target| target.answers_to(&row.host))
                    && !local_host.answers_to(&row.host);
                let verified = emitter && current;
                let authority = if verified {
                    SourceAuthority::Current
                } else if emitter {
                    SourceAuthority::CachedEmitter
                } else {
                    SourceAuthority::Migrated
                };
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
                collected.insert(
                    std::ptr::from_ref(row),
                    (authority, registry, report.source.as_str()),
                );
            }
        }
        Self {
            local,
            local_host,
            fleet,
            collected,
        }
    }

    fn authority(&self, row: &Finding) -> SourceAuthority {
        // Protect a stored alarm without trusting acknowledgements or clears copied from a peer.
        match self.collected.get(&std::ptr::from_ref(row)) {
            Some((source, _, _)) => *source,
            None if self.local_host.answers_to(&row.host)
                || (row.is_open() && row.ack.is_none()) =>
            {
                SourceAuthority::Current
            }
            None => SourceAuthority::Migrated,
        }
    }

    fn incident<'b>(&self, row: &'b Finding) -> Option<inbox::IncidentOwner<'b>> {
        let verified = match self.collected.get(&std::ptr::from_ref(row)) {
            Some((source, _, _)) => *source == SourceAuthority::Current,
            None => self.local_host.answers_to(&row.host),
        };
        verified
            .then(|| inbox::incident_owner(&row.check, &row.evidence))
            .flatten()
    }

    /// Use the emitter's registry, or indicate that its metadata was unavailable.
    fn for_row(&self, row: &Finding) -> RegistryOwner {
        if let Some((_, source, _)) = self.collected.get(&std::ptr::from_ref(row)) {
            return source.clone();
        }
        if self.local_host.answers_to(&row.host) {
            return RegistryOwner::resolve(self.local, &row.check);
        }
        match self.fleet.get(&row.host.to_lowercase()) {
            Some(checks) => checks
                .get(&row.check)
                .cloned()
                .unwrap_or(RegistryOwner::Unavailable),
            None => RegistryOwner::Unavailable,
        }
    }

    fn emitter(&self, row: &Finding) -> Option<&str> {
        match self.collected.get(&std::ptr::from_ref(row)) {
            Some((SourceAuthority::Migrated, _, _)) => None,
            Some((_, _, source)) => Some(source),
            None if stored_here(self.local_host, row) => Some(&self.local_host.id),
            None => None,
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
    for mut members in inbox::cause_groups(rows, open_only, |row| ownership.authority(row)) {
        members.sort_unstable_by(|a, b| (a.last_seen, &a.id).cmp(&(b.last_seen, &b.id)));
        let incident = members
            .iter()
            .copied()
            .rev()
            .find_map(|row| ownership.incident(row));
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
        let host = finding::one_line(&row.host, 160);
        line.push_str(&format!(" opening={}", Opening::from(row)));
        if let Some(emitter) = ownership.emitter(row) {
            line.push_str(&format!(" emitter={emitter}"));
        }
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
            let mut ids: Vec<_> = members.iter().map(|row| row.id.as_str()).collect();
            ids.sort_unstable();
            let ids = ids.join(",");
            line.push_str(&format!(
                " host={host} first={first} owner={owner} item={item} ids={ids}"
            ));
        } else {
            line.push_str(&format!(" host={host}"));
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
