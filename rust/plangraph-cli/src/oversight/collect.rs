use super::config::valid_id;
use super::finding::{one_line, Finding, Severity, Signal};
use super::inbox::{read_json, write_json, Reading, Store};
use pg_worker_core::host_command::{
    capture_with_environment_until, child_stdin, output, output_before, ssh, wsl_exec,
};
use pg_worker_core::hosts::{same_name, HostEntry, HostRegistry};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

pub(super) const REMOTE_TIMEOUT: Duration = Duration::from_secs(8);

pub(super) struct Target {
    pub id: String,
    pub aliases: Vec<String>,
    pub route: Option<String>,
    pub wsl: Option<(String, Option<String>)>,
}

impl Target {
    /// Whether a host that calls itself `name` is this one.
    fn answers_to(&self, name: &str) -> bool {
        let mut names = std::iter::once(&self.id).chain(&self.aliases);
        names.any(|known| same_name(known, name))
    }
}

pub(super) struct RemoteInbox {
    pub line: String,
    pub findings: Vec<Finding>,
    pub comparison: Option<serde_json::Value>,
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
        let cached = store
            .root
            .join("collect")
            .join(role)
            .join(format!("{}.json", target.id));
        let result = fetch(target, role).and_then(|text| parse_remote(&text, target, role));
        let (report, reason) = match result {
            Ok(report) => {
                if write_json(&cached, &report.findings).is_err() {
                    eprintln!(
                        "oversight: cannot write remote inbox cache for {}",
                        target.id
                    );
                }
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
                    line: format!("RUNNER STALE {} unknown", target.id),
                    findings,
                    comparison: None,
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

/// Locate a remote finding using readable caches, then verify live reports on a cache miss.
pub(super) fn cached_target<'a>(
    store: &Store,
    role: &str,
    id: &str,
    targets: &'a [Target],
) -> Result<Option<&'a Target>, String> {
    if !valid_id(id) || !valid_id(role) {
        return Err("invalid inbox role or finding identifier".into());
    }
    let mut matched = None;
    for target in targets {
        if !valid_id(&target.id) {
            return Err("invalid inventory host label".into());
        }
        let path = store
            .root
            .join("collect")
            .join(role)
            .join(format!("{}.json", target.id));
        let cached: Option<Vec<Finding>> = read_json(&path).unwrap_or_default();
        if cached.is_some_and(|rows| rows.iter().any(|row| row.id == id)) {
            if matched.is_some() {
                return Err("finding ID appears in more than one remote inbox".into());
            }
            matched = Some(target);
        }
    }
    Ok(matched)
}

/// Find the owner of a displayed finding even if a previous cache publication failed.
pub(super) fn fresh_target<'a>(
    targets: &'a [Target],
    role: &str,
    id: &str,
    mut fetch: impl FnMut(&Target, &str) -> Result<String, String>,
) -> Result<Option<&'a Target>, String> {
    if !valid_id(id) || !valid_id(role) {
        return Err("invalid inbox role or finding identifier".into());
    }
    let mut matched = None;
    for target in targets {
        if let Ok(report) = fetch(target, role).and_then(|text| parse_remote(&text, target, role)) {
            if report.findings.iter().any(|row| row.id == id) && matched.replace(target).is_some() {
                return Err("finding ID appears in more than one remote inbox".into());
            }
        }
    }
    Ok(matched)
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
    command.args(["ack", id, "--role", role]);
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
    output(&mut command, REMOTE_TIMEOUT)
        .map(|_| ())
        .map_err(|e| format!("remote acknowledgement failed: {e}"))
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
        let number = age
            .strip_suffix('s')
            .and_then(|age| age.parse::<i64>().ok());
        age == "unknown" || number.is_some()
    };
    let fields = line.split_whitespace().collect::<Vec<_>>();
    let (state, name, age) = match fields.as_slice() {
        ["RUNNER", state @ ("OK" | "STALE"), name, age] => (*state, *name, *age),
        ["RUNNER", "OK" | "STALE", age] if seconds(age) => return Err(wrong("has no host label")),
        _ => return Err(wrong("has an invalid runner line")),
    };
    if !target.answers_to(name) {
        return Err(wrong("carries another host's label"));
    }
    if !seconds(age) {
        return Err(wrong("has no age number"));
    }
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
        line: format!("RUNNER {state} {host} {age}"),
        findings,
        comparison,
    })
}

/// Read a remote role inbox over the registered SSH route.
pub(super) fn remote(target: &Target, role: &str) -> Result<String, String> {
    remote_before(target, role, None)
}

/// Request coverage alongside findings, preserving old inbox readers on mixed releases.
pub(super) fn remote_with_coverage(target: &Target, role: &str) -> Result<String, String> {
    let deadline = Instant::now() + REMOTE_TIMEOUT;
    let mut command = remote_command(target)?;
    command.args(["inbox", "--role", role, "--json", "--coverage"]);
    child_stdin(&mut command, None);
    let result = capture_with_environment_until(&mut command, deadline)
        .map_err(|error| format!("remote inbox unavailable: {error}"))?;
    if result.status.success() {
        String::from_utf8(result.stdout).map_err(|_| "remote inbox is not UTF-8".into())
    } else if String::from_utf8_lossy(&result.stderr).contains("usage: plangraph oversight") {
        remote_before(target, role, Some(deadline))
    } else {
        Err(format!("remote inbox unavailable: {}", result.status))
    }
}

/// Bound the ordinary inbox read by the collection deadline when retrying an old release.
fn remote_before(target: &Target, role: &str, deadline: Option<Instant>) -> Result<String, String> {
    let mut command = remote_command(target)?;
    command.args(["inbox", "--role", role, "--json"]);
    let bytes = output_before(&mut command, REMOTE_TIMEOUT, deadline)
        .map_err(|e| format!("remote inbox unavailable: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "remote inbox is not UTF-8".into())
}

/// Attempt delivery once per urgent transition and keep failures visible.
pub(super) fn notify_transitions(
    findings: &[Finding],
    mut send: impl FnMut(&str, &str) -> Result<(), String>,
) -> Vec<(String, String)> {
    let mut failures = Vec::new();
    for finding in findings {
        let message = one_line(
            &format!(
                "URGENT {} {} {}",
                finding.id, finding.check, finding.summary
            ),
            300,
        );
        for role in &finding.to {
            if let Err(error) = send(role, &message) {
                failures.push((
                    finding.id.clone(),
                    one_line(&pg_worker_core::redact::redact(&error), 150),
                ));
            }
        }
    }
    failures
}
