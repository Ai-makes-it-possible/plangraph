use super::config::valid_id;
use super::finding::{one_line, Finding, Severity, Signal};
use super::inbox::{read_json, reconcile_copies, write_json, Reading, SourceAuthority, Store};
use pg_worker_core::host_command::{output, ssh, wsl_exec};
use pg_worker_core::hosts::{same_name, HostEntry, HostRegistry};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub(super) mod pages;

pub(super) const REMOTE_TIMEOUT: Duration = Duration::from_secs(8);

pub(super) struct Target {
    pub id: String,
    pub aliases: Vec<String>,
    pub route: Option<String>,
    pub wsl: Option<(String, Option<String>)>,
}

impl Target {
    /// Whether a host that calls itself `name` is this one.
    pub(super) fn answers_to(&self, name: &str) -> bool {
        let mut names = std::iter::once(&self.id).chain(&self.aliases);
        names.any(|known| same_name(known, name))
    }

    pub(super) fn cache_path(&self, store: &Store, role: &str) -> PathBuf {
        store
            .root
            .join("collect")
            .join(role)
            .join(format!("{}.json", self.id))
    }
}

/// Use the local inventory entry when available and the runner label on standalone hosts.
pub(super) fn local_target(config_dir: &Path, host: &str) -> Target {
    inventory_self(config_dir).unwrap_or_else(|| standalone_target(host))
}

pub(super) fn inventory_self(config_dir: &Path) -> Option<Target> {
    let registry = HostRegistry::load(&config_dir.join("hosts.json")).ok()?;
    Some(target(registry.self_host()))
}

pub(super) fn standalone_target(host: &str) -> Target {
    Target {
        id: host.into(),
        aliases: Vec::new(),
        route: None,
        wsl: None,
    }
}

pub(super) struct RemoteInbox {
    pub source: String,
    pub line: String,
    pub findings: Vec<Finding>,
    pub comparison: Option<serde_json::Value>,
    retained: Vec<Finding>,
}

impl RemoteInbox {
    pub(super) fn rows(&self) -> impl Iterator<Item = (&Finding, bool)> {
        let current = self.line.starts_with("RUNNER OK ");
        self.findings
            .iter()
            .map(move |row| (row, current))
            .chain(self.retained.iter().map(|row| (row, false)))
    }

    /// Refresh the cache without losing an open copy that the reply has not superseded.
    fn merge_cache(&mut self, path: &Path, target: &Target) {
        let prior: Vec<Finding> = read_json(path).unwrap_or_default().unwrap_or_default();
        let retained: HashSet<_> = prior
            .iter()
            .filter(|row| row.is_open())
            .map(std::ptr::from_ref)
            .collect();
        let rows: Vec<_> = self
            .findings
            .iter()
            .chain(prior.iter().filter(|row| row.is_open()))
            .collect();
        let current = self.line.starts_with("RUNNER OK ");
        let selected = reconcile_copies(rows, |row| {
            if !target.answers_to(&row.host) {
                SourceAuthority::Migrated
            } else if current && !retained.contains(&std::ptr::from_ref(row)) {
                SourceAuthority::Current
            } else {
                SourceAuthority::CachedEmitter
            }
        });
        if write_json(path, &selected).is_err() {
            eprintln!(
                "oversight: cannot write remote inbox cache for {}",
                target.id
            );
        }
        self.retained = selected
            .into_iter()
            .filter(|row| retained.contains(&std::ptr::from_ref(*row)))
            .cloned()
            .collect();
    }
}

/// Resolve remote inbox targets from the registry in the command's config directory.
pub(super) fn targets(config_dir: &Path) -> Result<Vec<Target>, String> {
    let inventory = HostRegistry::load(&config_dir.join("hosts.json"))
        .map_err(|e| format!("cannot read host inventory: {e}"))?;
    let own = &inventory.self_host().id;
    Ok(inventory
        .hosts
        .iter()
        .filter(|host| host.id != *own && !host.inventory_only())
        .map(target)
        .collect())
}

/// How to reach one registered host.
pub(super) fn target(host: &HostEntry) -> Target {
    Target {
        id: host.id.clone(),
        aliases: host.aliases.clone(),
        route: host.ssh_route(),
        wsl: host
            .wsl_distro
            .clone()
            .map(|distro| (distro, host.env.get("PATH").cloned())),
    }
}

/// Refresh cached remote findings and observe stale runners.
pub(super) fn collect(
    store: &Store,
    role: &str,
    now: i64,
    targets: &[Target],
    mut fetch: impl FnMut(&Target, &str) -> Result<String, String>,
) -> Result<Vec<RemoteInbox>, String> {
    if !valid_id(role) {
        return Err("invalid inbox role".into());
    }
    let mut reports = Vec::new();
    let mut conditions = Vec::new();
    for target in targets {
        if !valid_id(&target.id) {
            return Err("invalid inventory host label".into());
        }
        let cached = target.cache_path(store, role);
        let result = fetch(target, role).and_then(|text| parse_remote(&text, target, role));
        let (report, reason) = match result {
            Ok(mut report) => {
                report.merge_cache(&cached, target);
                let reason = report
                    .line
                    .starts_with("RUNNER STALE")
                    .then_some("remote heartbeat is stale".into());
                (report, reason)
            }
            Err(error) => {
                // A failed collection preserves the last verified remote listing.
                let (findings, error) = match read_json(&cached) {
                    Ok(findings) => (findings.unwrap_or_default(), error),
                    Err(cache_error) => (
                        Vec::new(),
                        format!("{error}; cannot read remote inbox cache: {cache_error}"),
                    ),
                };
                let report = RemoteInbox {
                    source: target.id.clone(),
                    line: format!("RUNNER STALE {} unknown", target.id),
                    findings,
                    comparison: None,
                    retained: Vec::new(),
                };
                (report, Some(error))
            }
        };
        conditions.push((target.id.as_str(), reason));
        reports.push(report);
    }
    if !conditions.is_empty() {
        store.edit(|inbox| {
            for (host, reason) in conditions {
                observe_stale(inbox, host, now, reason.as_deref());
            }
            Ok(())
        })?;
    }
    Ok(reports)
}

/// Display missing or stale feeder comparisons even when a remote runner has no finding.
pub(super) fn feeder_coverage(
    config: &Path,
    reports: &[RemoteInbox],
    local: Option<&serde_json::Value>,
    now: i64,
) -> Vec<String> {
    let Ok(registry) = HostRegistry::load(&config.join("hosts.json")) else {
        return vec!["FEEDER-SHADOW coverage unavailable: host inventory unreadable".into()];
    };
    registry
        .hosts
        .iter()
        .filter(|host| {
            !host.inventory_only() && host.roles.contains(&pg_worker_core::hosts::Role::Implement)
        })
        .map(|host| {
            let evidence = if host.id == registry.self_host().id {
                local
            } else {
                reports
                    .iter()
                    .find(|row| {
                        row.line.starts_with("RUNNER OK")
                            && row.line.split_whitespace().nth(2) == Some(host.id.as_str())
                    })
                    .and_then(|row| row.comparison.as_ref())
            };
            if let Some(evidence) = evidence.filter(|data| {
                data["latest_at"].as_i64().is_some_and(|at| {
                    (now.saturating_sub(crate::feeder::shadow::WINDOW_SECONDS)..=now).contains(&at)
                })
            }) {
                format!("FEEDER-SHADOW {} {evidence}", host.id)
            } else {
                format!("FEEDER-SHADOW {} missing or stale comparison", host.id)
            }
        })
        .collect()
}

/// Apply the reachable or stale condition for a remote runner.
fn observe_stale(inbox: &mut super::inbox::Inbox, host: &str, now: i64, reason: Option<&str>) {
    let signal = reason.map(|reason| {
        let mut signal = Signal::new(
            "",
            Severity::Urgent,
            &format!("cannot verify runner heartbeat on {host}"),
        );
        signal.evidence =
            serde_json::json!({"reason": one_line(&pg_worker_core::redact::redact(reason), 150)});
        signal
    });
    inbox.observe(
        &Reading {
            host,
            check: "oversight.stale",
            probe: None,
            dedup: "oversight.stale:<host>",
            to: &["overseer".into()],
            now,
            period: 60,
            clear_after: 3,
        },
        signal.into_iter().collect(),
    );
}

/// Reach the guest executable through its configured Windows SSH hop, if present.
pub(super) fn remote_command(target: &Target) -> Result<Command, String> {
    let route = target
        .route
        .as_deref()
        .ok_or("inventory host has no SSH route")?;
    let mut command = ssh(route).map_err(|e| e.to_string())?;
    if let Some((distro, path)) = &target.wsl {
        command.args(wsl_exec(distro, path.as_deref()).map_err(|e| e.to_string())?);
        command.arg("plangraph");
    } else {
        command.arg("~/.local/bin/plangraph");
    }
    command.arg("oversight");
    Ok(command)
}

/// Send an acknowledgement to the host that owns the finding.
pub(super) fn remote_ack(
    target: &Target,
    role: &str,
    id: &str,
    flags: &std::collections::BTreeMap<&str, &str>,
) -> Result<(), String> {
    if !valid_id(id) || !valid_id(role) {
        return Err("invalid inbox role or finding identifier".into());
    }
    let mut command = remote_command(target)?;
    command.args([
        "ack",
        id,
        "--role",
        role,
        "--host",
        &target.id,
        "--local-only",
    ]);
    for flag in ["--item", "--lesson", "--fix"] {
        if let Some(value) = flags.get(flag) {
            if value.is_empty()
                || !value
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || b"-_.:".contains(&ch))
            {
                return Err("invalid acknowledgement key or SHA".into());
            }
            command.args([flag, value]);
        }
    }
    let reply = output(&mut command, REMOTE_TIMEOUT)
        .map_err(|e| format!("remote acknowledgement failed: {e}"))?;
    if String::from_utf8_lossy(&reply)
        .lines()
        .any(|line| line == format!("ACK {id}"))
    {
        Ok(())
    } else {
        Err("remote emitter did not confirm the acknowledgement".into())
    }
}

/// Verify a remote runner summary and its role-scoped findings. The reply is another host's
/// text: an error names the asked host and what was wrong, never what the reply said.
pub(super) fn parse_remote(text: &str, target: &Target, role: &str) -> Result<RemoteInbox, String> {
    let host = &target.id;
    let wrong = |what: &str| format!("the reply from {host} {what}");
    let (line, body) = text
        .split_once('\n')
        .ok_or_else(|| wrong("has no runner line"))?;
    let seconds = |age: &str| {
        age.strip_suffix('s')
            .and_then(|age| age.parse::<i64>().ok())
    };
    let fields = line.split_whitespace().collect::<Vec<_>>();
    let (state, name, age) = match fields.as_slice() {
        ["RUNNER", state @ ("OK" | "STALE"), name, age] => (*state, *name, *age),
        ["RUNNER", "OK" | "STALE", age] if *age == "unknown" || seconds(age).is_some() => {
            return Err(wrong("has no host label"));
        }
        _ => return Err(wrong("has an invalid runner line")),
    };
    if !target.answers_to(name) {
        return Err(wrong("carries another host's label"));
    }
    let age_seconds = seconds(age);
    if age != "unknown" && age_seconds.is_none() {
        return Err(wrong("has no age number"));
    }
    let state = if super::checks::heartbeat_is_stale(age_seconds) {
        "STALE"
    } else {
        state
    };
    let (rows, comparison) = body
        .rsplit_once("\nFEEDER-SHADOW ")
        .map_or((body, None), |(rows, evidence)| (rows, Some(evidence)));
    let findings: Vec<Finding> =
        serde_json::from_str(rows).map_err(|_| wrong("has invalid inbox rows"))?;
    let comparison = comparison.and_then(|data| serde_json::from_str(data).ok());
    if findings
        .iter()
        .any(|row| row.schema != 1 || !valid_id(&row.id) || !row.to.iter().any(|to| to == role))
    {
        return Err(wrong("has a row of an invalid schema, identifier or role"));
    }
    Ok(RemoteInbox {
        source: host.clone(),
        line: format!("RUNNER {state} {host} {age}"),
        findings,
        comparison,
        retained: Vec::new(),
    })
}

/// Read a remote role inbox over the registered SSH route.
pub(super) fn remote(target: &Target, role: &str) -> Result<String, String> {
    pages::listing(target, role, &[&["--reconcile"], &[]])
}

/// Request coverage alongside findings, preserving old inbox readers on mixed releases.
pub(super) fn remote_with_coverage(target: &Target, role: &str) -> Result<String, String> {
    pages::listing(
        target,
        role,
        &[&["--reconcile", "--coverage"], &["--coverage"], &[]],
    )
}
