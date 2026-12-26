//! Setup components that keep fleet sessions alive: what happens after a kill for memory,
//! how much the opencode service may take, and the pass that resumes a dead role. All of
//! them are for Linux with a user systemd.
use super::{
    apply,
    oversight::{configure_units, systemctl},
    Entry, Mode,
};
use crate::deploy_manifest::{
    setup::{memory_size, service_unit, SetupKind},
    Manifest,
};
use pg_worker_core::{hosts::HostEntry, priority::WORK_OOM_SCORE};
use std::path::Path;

#[path = "setup_mcp_off.rs"]
mod mcp_off;

/// One report row: what was looked at, its status and its exit code.
pub(super) type Row = (String, &'static str, i32);

const SCOPES: &str = "scope.d/10-oom-continue.conf";
const UNITS: &str = ".config/systemd/user";
/// Where the earlyoom package reads its arguments. Only root may write it.
const EARLYOOM: &str = "/etc/default/earlyoom";
/// The embedded sources of the unit families a component may name.
const SOURCES: [(&str, &str); 2] = [
    (
        "pg-fleet-revive.service",
        include_str!("../../../deploy/systemd/pg-fleet-revive.service"),
    ),
    (
        "pg-fleet-revive.timer",
        include_str!("../../../deploy/systemd/pg-fleet-revive.timer"),
    ),
];

/// Report a requirement using the validated manifest name and a fixed status.
pub(super) fn row(
    report: &mut (i32, Vec<String>),
    name: &str,
    requirement: &str,
    status: &str,
    code: i32,
) {
    report.0 = report.0.max(code);
    report.1.push(format!("{name} {requirement} {status}"));
}

/// Inspect or repair one component. Apply changes nothing without a user systemd.
pub(super) fn run(
    home: &Path,
    config: &Path,
    host: &HostEntry,
    mode: Mode,
    kind: &SetupKind,
) -> Vec<Row> {
    let ready = mode != Mode::Apply || matches!(systemctl(&["show-environment"]), Ok(true));
    let refused = |what: &str| vec![(what.to_owned(), "no-user-systemd", 2)];
    match kind {
        SetupKind::UserScopesContinue {} if !ready => refused(SCOPES),
        SetupKind::UserScopesContinue {} => {
            let content = "[Scope]\nOOMPolicy=continue\n";
            let (status, code) = drop_in(home, mode, SCOPES, content);
            vec![(SCOPES.to_owned(), status, code)]
        }
        SetupKind::OpencodeMcpOff {} if !ready => refused(mcp_off::FILES[0]),
        SetupKind::OpencodeMcpOff {} => {
            // The configuration root opencode reads is the one plangraph's own lives in.
            mcp_off::run(&config.parent().unwrap_or(config).join("opencode"), mode)
        }
        SetupKind::EarlyoomAvoid {} => {
            let file = host.env.get("PG_EARLYOOM_CONFIG");
            let file = file.map_or(EARLYOOM, |value| value.trim());
            let (status, code) = match (avoids_keeper(Path::new(file)), mode) {
                (true, _) => ("ok", 0),
                (false, Mode::Apply) => ("waiting", 1),
                (false, _) => ("missing", 1),
            };
            vec![("earlyoom-avoid-keeper".to_owned(), status, code)]
        }
        SetupKind::UnitMemory { unit, limit } => {
            let setting = |key: &str, default: &str| {
                host.env
                    .get(key)
                    .map_or_else(|| default.to_owned(), |value| value.trim().to_owned())
            };
            let unit = setting("PG_OPENCODE_UNIT", unit);
            let high = setting("PG_OPENCODE_MEMORY_HIGH", limit);
            let max = setting("PG_OPENCODE_MEMORY_MAX", limit);
            if !service_unit(&unit) {
                return vec![("PG_OPENCODE_UNIT".to_owned(), "invalid-setting", 2)];
            }
            if !memory_size(&high) || !memory_size(&max) {
                return vec![(unit, "invalid-setting", 2)];
            }
            if !ready {
                return refused(&unit);
            }
            let file = format!("{unit}.d/50-plangraph-memory.conf");
            // Writers and reviews run inside this service, so they die before any session.
            let content = format!(
                "[Service]\nMemoryHigh={high}\nMemoryMax={max}\nOOMScoreAdjust={WORK_OOM_SCORE}\n"
            );
            let (status, code) = drop_in(home, mode, &file, &content);
            vec![(unit, status, code)]
        }
        SetupKind::UserUnits { family, replaces } => {
            let timer = format!("{family}.timer");
            if !ready {
                return refused(&timer);
            }
            user_units(home, mode, family, replaces)
        }
        SetupKind::Package { .. }
        | SetupKind::SitePresence { .. }
        | SetupKind::Directory { .. }
        | SetupKind::WslInterop {} => Vec::new(),
    }
}

/// Whether the arguments earlyoom starts with avoid the Keeper's process name. A file that
/// cannot be read does not count.
fn avoids_keeper(file: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(file) else {
        return false;
    };
    let args = assigned(&text, "EARLYOOM_ARGS");
    // systemd splits the value into words and takes their quotes off.
    let Some(words) = args.as_deref().and_then(shlex::split) else {
        return false;
    };
    let mut words = words.iter().map(String::as_str);
    let mut avoid = None;
    while let Some(word) = words.next() {
        let value = match word.strip_prefix("--avoid") {
            Some("") => words.next(),
            Some(rest) => rest.strip_prefix('='),
            None => None,
        };
        avoid = value.or(avoid);
    }
    avoid.is_some_and(|value| {
        posix(value)
            && regex::Regex::new(value).is_ok_and(|regex| regex.is_match("plangraph-keepe"))
    })
}

/// The last value a systemd environment file gives `key`: comment lines are left out, a
/// quoted value may run over lines and a backslash at a line end continues it. None when
/// nothing sets it or a quote stays open.
fn assigned(text: &str, key: &str) -> Option<String> {
    let mut found = None;
    let mut chars = text.chars().peekable();
    while chars.peek().is_some() {
        let mut name = String::new();
        let mut equals = false;
        for c in chars.by_ref() {
            match c {
                '\n' => break,
                '=' if !name.trim_start().starts_with(['#', ';']) => {
                    equals = true;
                    break;
                }
                c => name.push(c),
            }
        }
        if !equals {
            continue;
        }
        let mut value = String::new();
        let mut quote = None;
        while let Some(c) = chars.next() {
            match (quote, c) {
                (None, '\n') => break,
                (None, '"' | '\'') => quote = Some(c),
                (Some(open), c) if c == open => quote = None,
                (None | Some('"'), '\\') => match chars.next() {
                    Some('\n') | None => {}
                    Some(next) => {
                        if quote.is_some() && !"\"\\`$".contains(next) {
                            value.push('\\');
                        }
                        value.push(next);
                    }
                },
                (_, c) => value.push(c),
            }
        }
        if name.trim() == key {
            found = quote.is_none().then_some(value);
        }
    }
    found
}

/// Whether earlyoom, which compiles a POSIX extended expression, reads `regex` as this
/// program does: no `(?` group and no escape of a letter or digit that only one of them knows.
fn posix(regex: &str) -> bool {
    let mut chars = regex.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let escaped = chars.next();
            if escaped.is_some_and(|c| c.is_alphanumeric() && !"wWsSbB".contains(c)) {
                return false;
            }
        }
    }
    !regex.contains("(?")
}

/// Compare or write one file under the user unit directory, and have systemd read it. Every
/// apply reloads: a file that is already right may be one an earlier reload never reached.
fn drop_in(home: &Path, mode: Mode, file: &str, content: &str) -> (&'static str, i32) {
    let (status, code) = unit_file(home, mode, file, content);
    if mode == Mode::Apply && code == 0 && !reloaded() {
        return ("reload-failed", 2);
    }
    (status, code)
}

/// Have the user systemd read its unit files again.
fn reloaded() -> bool {
    matches!(systemctl(&["daemon-reload"]), Ok(true))
}

/// Compare or write one file under the user unit directory with the file installer.
fn unit_file(home: &Path, mode: Mode, file: &str, content: &str) -> (&'static str, i32) {
    let entry = Entry {
        platforms: Vec::new(),
        architectures: Vec::new(),
        explicit: true,
        component: "fleet".into(),
        target: format!("{UNITS}/{file}"),
        format: "text".into(),
        content: content.into(),
        artifact: None,
    };
    let path = home.join(&entry.target);
    let exists = path.symlink_metadata().is_ok();
    match apply(home, &path, &entry, Mode::Check) {
        Err(_) => ("unsafe-path", 2),
        Ok("skipped") => ("ok", 0),
        Ok(_) => match mode {
            Mode::Check if exists => ("drift", 1),
            Mode::Check => ("missing", 1),
            Mode::DryRun if exists => ("would-update", 0),
            Mode::DryRun => ("would-install", 0),
            Mode::Apply => match apply(home, &path, &entry, mode) {
                Ok("installed") => ("installed", 0),
                Ok("updated") => ("updated", 0),
                Ok("skipped") => ("ok", 0),
                _ => ("write-failed", 2),
            },
        },
    }
}

/// Whether the unit is switched on or running.
fn switched_on(unit: &str) -> Result<(bool, bool), String> {
    Ok((
        systemctl(&["is-enabled", "--quiet", unit])?,
        systemctl(&["is-active", "--quiet", unit])?,
    ))
}

/// Install a timer family. The units it replaces are switched off only after its timer is
/// active and one run of its service has succeeded.
fn user_units(home: &Path, mode: Mode, family: &str, replaces: &[String]) -> Vec<Row> {
    let timer = format!("{family}.timer");
    let failed = |status: &'static str| vec![(timer.clone(), status, 2)];
    let Ok(manifest) = Manifest::parse(include_str!("../../../deploy/manifest.toml")) else {
        return failed("unknown-family");
    };
    let Some(unit) = manifest.unit.iter().find(|unit| unit.name == family) else {
        return failed("unknown-family");
    };
    let mut rows = Vec::new();
    for file in &unit.files {
        let Some((_, source)) = SOURCES.iter().find(|(name, _)| name == file) else {
            return failed("unknown-family");
        };
        // Apply leaves the writing to the unit installer below.
        let look = if mode == Mode::Apply {
            Mode::Check
        } else {
            mode
        };
        let (status, code) = unit_file(home, look, file, source);
        rows.push((file.clone(), status, code));
    }
    if rows.iter().any(|row| row.2 == 2) || mode == Mode::DryRun {
        return rows;
    }
    let current = rows.iter().all(|row| row.2 == 0);
    if mode == Mode::Check && !current {
        return rows;
    }
    let Ok((enabled, active)) = switched_on(&timer) else {
        return failed("no-user-systemd");
    };
    if mode == Mode::Check {
        let on = enabled && active;
        rows.push((timer, if on { "active" } else { "drift" }, i32::from(!on)));
        for old in replaces {
            match switched_on(old) {
                Ok((false, false)) => rows.push((old.clone(), "ok", 0)),
                Ok(_) => rows.push((old.clone(), "drift", 1)),
                Err(_) => rows.push((old.clone(), "no-user-systemd", 2)),
            }
        }
        return rows;
    }
    // While a replaced unit is on, the service has to succeed once more before it goes.
    let replacing = replaces
        .iter()
        .any(|old| !matches!(switched_on(old), Ok((false, false))));
    if !(current && enabled && active) || replacing {
        if configure_units(home, mode, &mut Vec::new(), family, &SOURCES).is_err() {
            return failed("start-failed");
        }
        for row in &mut rows {
            (row.1, row.2) = match row.1 {
                "missing" => ("installed", 0),
                "drift" => ("updated", 0),
                status => (status, 0),
            };
        }
    } else if !reloaded() {
        // Units that look current may be ones an earlier reload never reached.
        return failed("reload-failed");
    }
    if !matches!(systemctl(&["is-active", "--quiet", &timer]), Ok(true)) {
        return failed("not-active");
    }
    rows.push((timer, "active", 0));
    for old in replaces {
        rows.push(switch_off(old));
    }
    rows
}

/// Stop a replaced unit and keep it from coming back.
fn switch_off(unit: &str) -> Row {
    let done = switched_on(unit).and_then(|state| match state {
        (false, false) => Ok("ok"),
        (enabled, _) => {
            let args: &[&str] = if enabled {
                &["disable", "--now", unit]
            } else {
                &["stop", unit]
            };
            match systemctl(args)? {
                true => Ok("switched-off"),
                false => Ok("still-on"),
            }
        }
    });
    match done {
        Ok("still-on") => (unit.to_owned(), "still-on", 2),
        Ok(status) => (unit.to_owned(), status, 0),
        Err(_) => (unit.to_owned(), "no-user-systemd", 2),
    }
}
