use super::config::valid_id;
use super::finding::{one_line, Finding, Severity, Signal};
use super::inbox::{read_json, write_json, Reading, Store};
use pg_worker_core::host_command::{output, output_before, ssh, wsl_exec};
use pg_worker_core::hosts::{same_name, HostEntry, HostRegistry};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const REMOTE_TIMEOUT: Duration = Duration::from_secs(8);
/// All sends of a run together: the unit allows 90 s and the checks take up to 30 s of them.
const SEND_LIMIT: Duration = Duration::from_secs(40);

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
}

/// Resolve remote inbox targets from the registry in the command's config directory.
pub(super) fn targets(config_dir: &Path) -> Result<Vec<Target>, String> {
    let inventory = HostRegistry::load(&config_dir.join("hosts.json"))
        .map_err(|e| format!("cannot read host inventory: {e}"))?;
    Ok(inventory
        .hosts
        .iter()
        .filter(|host| host.id != inventory.self_host && !host.inventory_only())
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

/// Verify a remote runner summary and its role-scoped findings.
pub(super) fn parse_remote(text: &str, target: &Target, role: &str) -> Result<RemoteInbox, String> {
    let (line, body) = text
        .split_once('\n')
        .ok_or("remote inbox lacks a runner line")?;
    let fields = line.split_whitespace().collect::<Vec<_>>();
    let ["RUNNER", state @ ("OK" | "STALE"), name, age] = fields.as_slice() else {
        return Err("remote inbox has an invalid runner line".into());
    };
    let host = &target.id;
    if !target.answers_to(name) {
        return Err(format!("the reply names {name}, not {host}"));
    }
    if *age != "unknown"
        && age
            .strip_suffix('s')
            .and_then(|age| age.parse::<i64>().ok())
            .is_none()
    {
        return Err("remote runner age is invalid".into());
    }
    let findings: Vec<Finding> =
        serde_json::from_str(body).map_err(|_| "invalid remote inbox rows")?;
    if findings
        .iter()
        .any(|row| row.schema != 1 || !valid_id(&row.id) || !row.to.iter().any(|to| to == role))
    {
        return Err("remote inbox row has an invalid schema, identifier or role".into());
    }
    Ok(RemoteInbox {
        line: format!("RUNNER {state} {host} {age}"),
        findings,
    })
}

/// Read a remote role inbox over the registered SSH route.
pub(super) fn remote(target: &Target, role: &str) -> Result<String, String> {
    let mut command = remote_command(target)?;
    command.args(["inbox", "--role", role, "--json"]);
    let bytes = output(&mut command, REMOTE_TIMEOUT)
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

/// One recipient's time when `recipients` share what the unit leaves for sending.
pub(super) fn recipient_limit(recipients: usize) -> Duration {
    let share = SEND_LIMIT / u32::try_from(recipients.max(1)).unwrap_or(u32::MAX);
    share.min(REMOTE_TIMEOUT)
}

/// The sender of one run's urgent lines: every recipient has a time limit of its own, so that a
/// slow one takes none of another's.
pub(super) fn bus<'a>(
    home: &'a Path,
    urgent: &[Finding],
) -> impl FnMut(&str, &str) -> Result<(), String> + 'a {
    let recipients: BTreeSet<_> = urgent.iter().flat_map(|finding| &finding.to).collect();
    let limit = recipient_limit(recipients.len());
    let mut used = BTreeMap::<String, Duration>::new();
    move |role, message| {
        let used = used.entry(role.to_owned()).or_default();
        let began = Instant::now();
        let result = push(home, role, message, began + limit.saturating_sub(*used));
        *used += began.elapsed();
        result
    }
}

/// Publish an urgent finding through the local fleet bus client. It exits 0 for a line it only
/// queued ("queued <id> (will retry)"), which has not been delivered.
fn push(home: &Path, role: &str, message: &str, deadline: Instant) -> Result<(), String> {
    let mut command = Command::new(home.join(".local/bin/fleet-msg"));
    command.args(["send", role, message]);
    let reply =
        output_before(&mut command, REMOTE_TIMEOUT, Some(deadline)).map_err(|e| e.to_string())?;
    let reply = String::from_utf8_lossy(&reply);
    if reply.lines().any(|line| line.starts_with("sent ")) {
        Ok(())
    } else {
        Err(format!("fleet-msg did not send: {}", one_line(&reply, 80)))
    }
}
