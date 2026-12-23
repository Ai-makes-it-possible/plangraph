//! The finished runs of the manifest services, from the journal and each run's result.
use super::{monitored, properties, scope_label, systemctl, Context, Properties, Scope, Unit};
use crate::oversight::checks::always_failing::{records, Run, LOOKBACK};
use pg_worker_core::redact_carry::Carry;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// systemd's message ids of a unit that failed, and of one that started or ended well.
const FAILED: [&str; 2] = [
    "d9b373ed55a64feb8242e02dbe79a49c",
    "be02cf6855d2428ba40df7e9d022f03d",
];
const SUCCEEDED: &str = "7ad2d189f7e94e70a38c781354912448";
const STARTED: &str = "39f53479d3a045ac8e11786248231fbf";
/// A service that is still up this long after its start has started well; a younger one may
/// be the next turn of a crash loop.
const SETTLED: i64 = 600;
const FIELDS: &str = "--output-fields=MESSAGE,MESSAGE_ID,JOB_RESULT,USER_UNIT,UNIT,_SYSTEMD_UNIT,\
_SYSTEMD_USER_UNIT,USER_INVOCATION_ID,INVOCATION_ID,_SYSTEMD_INVOCATION_ID,SYSLOG_IDENTIFIER";

#[derive(Default)]
pub(in crate::oversight::checks) struct Read {
    pub runs: Vec<Run>,
    /// Services whose timer is off, or that have no timer and are inactive.
    pub stopped: BTreeSet<String>,
    /// Services whose state or journal rows were only partly read.
    pub partial: BTreeSet<String>,
    pub problems: Vec<String>,
}

#[derive(Default)]
struct Invocation {
    at: i64,
    ok: bool,
    started: Option<i64>,
    failed: Option<String>,
    reported: Option<String>,
    last_line: Option<String>,
    carry: Carry,
}

fn manager(scope: Scope) -> &'static str {
    match scope {
        Scope::User => "--user",
        Scope::System => "--system",
    }
}

fn journal_args(scope: Scope, services: &[&str]) -> Vec<String> {
    // An hour more than is judged, so that a key which began earlier is read from its start.
    let since = format!("-{}h", LOOKBACK / 3600 + 1);
    let mut args: Vec<String> = [
        manager(scope),
        "--since",
        &since,
        "--output=json",
        FIELDS,
        "--no-pager",
        "-q",
        // Without it a long message comes back as null.
        "--all",
    ]
    .map(str::to_owned)
    .into();
    for name in services {
        args.extend(["-u".to_owned(), (*name).to_owned()]);
    }
    args
}

/// The line a program prints when it reports its own failure.
fn own_report(line: &str) -> Option<String> {
    if line.starts_with('{') {
        return serde_json::from_str::<Value>(line)
            .ok()
            .and_then(|mut row| {
                // A service that ships in shadow mode refuses for real: that is all its run does.
                if row["decision"] == "refused" || row["error"] == true {
                    row["dry_run"] = Value::Bool(false);
                }
                records::reported(&row)
            });
    }
    ["ALERT ", "ERROR ", "error:", "BLOCKED ", "REFUSED "]
        .iter()
        .any(|prefix| line.starts_with(prefix))
        .then(|| line.to_owned())
}

/// The receipt of a cleanup that freed something and met no error answers its alert.
fn cleaned(line: &str) -> bool {
    serde_json::from_str::<Value>(line).is_ok_and(|row| {
        row["freed_bytes"].as_u64().is_some_and(|bytes| bytes > 0)
            && records::reported(&row).is_none()
    })
}

/// Fold one journal row into the invocation it belongs to.
fn observe(runs: &mut BTreeMap<(String, String), Invocation>, row: &Value) -> Option<()> {
    let first = |fields: &[&str]| fields.iter().find_map(|field| row[*field].as_str());
    let unit = first(&["USER_UNIT", "UNIT", "_SYSTEMD_USER_UNIT", "_SYSTEMD_UNIT"])?;
    let id = first(&[
        "USER_INVOCATION_ID",
        "INVOCATION_ID",
        "_SYSTEMD_INVOCATION_ID",
    ])?;
    let at = row["__REALTIME_TIMESTAMP"].as_str()?.parse::<i64>().ok()? / 1_000_000;
    let run = runs.entry((unit.to_owned(), id.to_owned())).or_default();
    run.at = run.at.max(at);
    let message = row["MESSAGE"].as_str().unwrap_or_default();
    if row["SYSLOG_IDENTIFIER"] == "systemd" {
        let id = row["MESSAGE_ID"].as_str().unwrap_or_default();
        if FAILED.contains(&id) || row["JOB_RESULT"] == "failed" {
            // The first failure message names the result of the process.
            run.failed.get_or_insert_with(|| message.to_owned());
        }
        run.ok |= id == SUCCEEDED;
        if id == STARTED && row["JOB_RESULT"] != "failed" {
            run.started = Some(at);
        }
    } else if !message.is_empty() {
        // A row that starts inside a key reports nothing, however it goes on.
        let inside = run.carry.is_open();
        let part = format!("{message}\n");
        let shown = run.carry.redact(&part, pg_worker_core::redact::redact);
        let shown = shown.trim_end();
        // A line inside a key that runs over several rows says nothing.
        if !shown.is_empty() {
            run.last_line = Some(shown.to_owned());
            if !inside {
                if let Some(report) = own_report(message) {
                    run.reported = Some(report);
                } else if cleaned(message)
                    && run
                        .reported
                        .as_deref()
                        .is_some_and(|report| report.starts_with("ALERT "))
                {
                    run.reported = None;
                }
            }
        }
    }
    Some(())
}

/// Read one manager's services: their state now and their runs of the last 30 hours.
fn scope_runs(ctx: &Context<'_>, scope: Scope, units: &[Unit], read: &mut Read) {
    let named = |suffix: &str| -> Vec<&str> {
        units
            .iter()
            .filter(|unit| unit.scope == scope && unit.name.ends_with(suffix))
            .map(|unit| unit.name.as_str())
            .collect()
    };
    let services = named(".service");
    if services.is_empty() {
        return;
    }
    let label = scope_label(scope);
    let mut show = vec!["show", "--property=Id,ActiveState,Type"];
    show.extend(services.iter().copied().chain(named(".timer")));
    // Services that run once, and services without a timer that are up now.
    let mut oneshot = BTreeSet::new();
    let mut serving = BTreeSet::new();
    match systemctl(ctx.probe, scope, &show) {
        Ok(text) => {
            let states: BTreeMap<String, Properties> = text
                .split("\n\n")
                .filter_map(|block| properties(block).ok())
                .filter_map(|state| Some((state.get("Id")?.clone(), state)))
                .collect();
            let is = |state: &Properties, value: &str| {
                state.get("ActiveState").is_some_and(|found| found == value)
            };
            for name in &services {
                let timer = name.replace(".service", ".timer");
                let off = match states.get(&timer) {
                    Some(state) => !is(state, "active"),
                    // A service that fails is left failed or restarting, a stopped one inactive.
                    None => states.get(*name).is_some_and(|state| is(state, "inactive")),
                };
                if off {
                    read.stopped.insert((*name).to_owned());
                }
                if let Some(state) = states.get(*name) {
                    if state.get("Type").is_some_and(|kind| kind == "oneshot") {
                        oneshot.insert((*name).to_owned());
                    } else if !states.contains_key(&timer) && is(state, "active") {
                        serving.insert((*name).to_owned());
                    }
                }
            }
        }
        Err(error) => {
            read.problems.push(format!("{label} unit states: {error}"));
            read.partial
                .extend(services.iter().map(|name| (*name).to_owned()));
        }
    }
    // Without access the system journal answers with nothing, which proves no health.
    if scope == Scope::System {
        let own = ctx
            .probe
            .run("journalctl", &["--system", "-q", "-n", "1", "_PID=1"]);
        if !own.is_ok_and(|out| !out.stdout.trim().is_empty()) {
            read.problems.push("system journal unreadable".into());
            return;
        }
    }
    let args = journal_args(scope, &services);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let mut invocations = BTreeMap::new();
    let mut damaged = 0;
    let journal = ctx.probe.lines("journalctl", &args, &mut |line| {
        match serde_json::from_str::<Value>(line) {
            Ok(row) => {
                observe(&mut invocations, &row);
            }
            Err(_) => damaged += 1,
        }
        Ok(())
    });
    if let Err(error) = journal {
        read.problems
            .push(format!("{label} journal unreadable: {error}"));
        return;
    }
    if damaged > 0 {
        read.partial
            .extend(services.iter().map(|name| (*name).to_owned()));
        read.problems
            .push(format!("{damaged} {label} journal rows are unreadable"));
    }
    for ((unit, _), run) in invocations {
        // A run once has its result when its start job ends. A service without a timer has
        // started well once it stays up; a timed one must end to succeed.
        let ok = run.ok
            || run.started.is_some_and(|at| {
                oneshot.contains(&unit) || (serving.contains(&unit) && ctx.now - at >= SETTLED)
            });
        if !services.contains(&unit.as_str()) || !(ok || run.failed.is_some()) {
            continue;
        }
        let cause = match run.failed {
            Some(failed) => Some(run.reported.or(run.last_line).unwrap_or(failed)),
            None => run.reported,
        };
        read.runs.push(Run::new(unit, run.at, cause.as_deref()));
    }
}

/// Read the runs of every manifest service that this host is expected to run.
pub(in crate::oversight::checks) fn read(ctx: &Context<'_>) -> Result<Read, String> {
    let (units, problems) = monitored(ctx, &[".service", ".timer"])?;
    let mut read = Read {
        problems,
        ..Read::default()
    };
    for scope in [Scope::User, Scope::System] {
        scope_runs(ctx, scope, &units, &mut read);
    }
    Ok(read)
}

#[cfg(test)]
#[path = "journal_runs_tests.rs"]
mod tests;
