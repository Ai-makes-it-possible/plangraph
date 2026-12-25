//! Linux/systemd breaker. Keep the timer enabled so a trip can heal on a later tick.
#[path = "unit_breaker/child.rs"]
mod child;
#[path = "unit_breaker/migrate.rs"]
mod migrate;

use chrono::{DateTime, Utc};
use pg_worker_core::run::record_io::atomic_write_private;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const HALF_OPEN_SECONDS: i64 = 15 * 60;
const DEFAULT_TIMEOUT: u64 = 120;
const MAX_TIMEOUT: u64 = 3600;
const USAGE: &str = "usage: unit-breaker --unit NAME [--threshold N] [--timeout-seconds N] -- COMMAND... | status | reset NAME | migrate [--dry-run]";

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct State {
    count: u64,
    sig: String,
    updated: String,
    tripped: bool,
    alerted: bool,
}
fn read(path: &Path) -> Result<State> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(e.into()),
    }
}
fn save(path: &Path, state: &State) -> Result<()> {
    Ok(atomic_write_private(path, &serde_json::to_vec(state)?)?)
}
fn unit_name(unit: &str) -> Result<()> {
    if unit.is_empty()
        || unit.starts_with('.')
        || !unit
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
    {
        return Err("invalid unit name".into());
    }
    Ok(())
}
fn lock(dir: &Path, unit: &str) -> Result<File> {
    fs::create_dir_all(dir)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(format!("{unit}.lock")))?;
    file.try_lock().map_err(|e| format!("breaker busy: {e}"))?;
    Ok(file)
}
fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn item_path(dir: &Path, unit: &str) -> PathBuf {
    dir.join("needs-you").join(format!("{unit}.json"))
}
fn clear(dir: &Path, unit: &str) -> Result<()> {
    remove(&dir.join(format!("{unit}.tripped")))?;
    remove(&item_path(dir, unit))
}
fn notify(dir: &Path, unit: &str, state: &mut State) -> Result<()> {
    let item = item_path(dir, unit);
    if state.alerted && item.exists() {
        return Ok(());
    }
    // A legacy alerted=true record may lack the item. Keep publication pending
    // until BOTH the durable item and routing line have been written.
    state.alerted = false;
    save(&dir.join(format!("{unit}.json")), state)?;
    let line = format!("{} BREAKER {unit} tripped after {} failures; owner=routing; needs-you={}; half-open after 15min\n",
        state.updated, state.count, item.display());
    atomic_write_private(
        &item,
        &serde_json::to_vec(&json!({
            "kind":"needs-you", "owner":"routing", "unit":unit,
            "updated":state.updated, "action":"Inspect failure; reset immediately if recycling is blocked",
            "reset":format!("unit-breaker reset {unit}")
        }))?,
    )?;
    if let Some(inbox) = std::env::var_os("AUTOOS_ALERT_INBOX") {
        // Do not change an existing routing inbox's permissions.
        let mut file = OpenOptions::new().create(true).append(true).open(inbox)?;
        file.write_all(line.as_bytes())?;
        file.sync_all()?;
    } else {
        io::stderr().write_all(line.as_bytes())?;
    }
    state.alerted = true;
    save(&dir.join(format!("{unit}.json")), state)
}
fn failure_class(code: i32, last: &str) -> &'static str {
    if matches!(code, 2 | 3) {
        "startup"
    } else if ["OSError", "WinError", "PermissionError"]
        .iter()
        .any(|s| last.contains(s))
    {
        "io"
    } else if last.contains("MemoryError") || last.contains("floor unreadable") {
        "memory"
    } else if code >= 128 || last.contains("Traceback") || last.contains("Unhandled exception:") {
        "crash"
    } else {
        "other"
    }
}
struct Wrapped<'a> {
    unit: &'a str,
    threshold: u64,
    timeout: Duration,
    cmd: &'a [String],
}
fn parse(args: &[String]) -> Result<Wrapped<'_>> {
    let [flag, unit, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    if flag != "--unit" {
        return Err(USAGE.into());
    }
    unit_name(unit)?;
    let (mut threshold, mut timeout, mut rest) = (5, DEFAULT_TIMEOUT, rest);
    loop {
        match rest {
            [sep, cmd @ ..] if sep == "--" && !cmd.is_empty() => {
                if threshold == 0 || !(1..=MAX_TIMEOUT).contains(&timeout) {
                    return Err(USAGE.into());
                }
                return Ok(Wrapped {
                    unit,
                    threshold,
                    timeout: Duration::from_secs(timeout),
                    cmd,
                });
            }
            [option, value, tail @ ..] if option == "--threshold" => {
                threshold = value.parse()?;
                rest = tail;
            }
            [option, value, tail @ ..] if option == "--timeout-seconds" => {
                timeout = value.parse()?;
                rest = tail;
            }
            _ => return Err(USAGE.into()),
        }
    }
}
fn wrap(dir: &Path, run: &Wrapped<'_>) -> Result<i32> {
    let Wrapped {
        unit,
        threshold,
        timeout,
        cmd,
    } = *run;
    let _lock = lock(dir, unit)?;
    let path = dir.join(format!("{unit}.json"));
    let mut state = read(&path)?;
    if state.tripped {
        let updated = DateTime::parse_from_rfc3339(&state.updated)?;
        if Utc::now().signed_duration_since(updated).num_seconds() < HALF_OPEN_SECONDS {
            notify(dir, unit, &mut state)?;
            eprintln!("unit-breaker: {unit} is tripped; half-open after 15min");
            return Ok(1);
        }
    }
    let (code, last) = match child::run(cmd, timeout) {
        Ok(result) => result,
        Err(e) => {
            eprintln!("unit-breaker: child launch/read failed: {e}");
            (1, "OSError".to_owned())
        }
    };
    if matches!(code, 130 | 143) {
        return Ok(code);
    }
    let now = Utc::now().to_rfc3339();
    if code == 0 {
        // Clear durable notifications before the trip, so a failed clear remains visible.
        clear(dir, unit)?;
        save(
            &path,
            &State {
                updated: now,
                ..State::default()
            },
        )?;
        return Ok(0);
    }
    let sig = failure_class(code, &last);
    let count = if state.sig == sig {
        state.count.saturating_add(1)
    } else {
        1
    };
    // A failed half-open run immediately re-trips, even if its failure class changed.
    let tripped = state.tripped || count >= threshold;
    state = State {
        count,
        sig: sig.into(),
        updated: now,
        tripped,
        alerted: state.alerted,
    };
    save(&path, &state)?;
    if tripped {
        notify(dir, unit, &mut state)?;
    }
    Ok(code)
}
fn main_result() -> Result<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["status"] => status(&migrate::places()?.current()?),
        ["reset", unit] => reset(unit),
        ["migrate"] => migrate::run(&migrate::places()?, false).map(|()| 0),
        ["migrate", "--dry-run"] => migrate::run(&migrate::places()?, true).map(|()| 0),
        _ => {
            let run = parse(&args)?;
            let places = migrate::places()?;
            let _import = places.shared()?;
            wrap(&places.current()?, &run)
        }
    }
}
fn status(dir: &Path) -> Result<i32> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    let mut paths = entries
        .map(|e| e.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    for path in paths
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
    {
        let state = read(path)?;
        if state.tripped {
            println!(
                "{} state=tripped count={} sig={}",
                path.file_stem().unwrap().to_string_lossy(),
                state.count,
                state.sig
            );
        }
    }
    Ok(0)
}
/// Before the import completes, a copy from a failed attempt must not outlive the reset.
fn reset(unit: &str) -> Result<i32> {
    unit_name(unit)?;
    let places = migrate::places()?;
    let _import = places.shared()?;
    let dir = places.current()?;
    let _lock = lock(&dir, unit)?;
    for dir in [&dir, &places.new] {
        clear(dir, unit)?;
        remove(&dir.join(format!("{unit}.json")))?;
    }
    Ok(0)
}
fn main() {
    let code = match main_result() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("unit-breaker: {e}");
            2
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrapped_command_has_two_minutes_unless_told_otherwise() {
        let args = ["--unit", "w.timer", "--", "true"].map(String::from);
        assert_eq!(parse(&args).unwrap().timeout, Duration::from_secs(120));
    }
}
