//! Record and read measured routing availability and credit sightings.
use crate::{atomic, fast_checks::replay};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

type Rows = BTreeMap<String, Map<String, Value>>;

#[derive(Default, Deserialize, Serialize)]
struct Ledger {
    #[serde(default)]
    legs: Rows,
    #[serde(default)]
    credits: Rows,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

/// Treat a missing ledger as empty. Refuse unreadable or structurally invalid state.
fn load(path: &Path) -> Result<Ledger, String> {
    atomic::regular(path).map_err(|error| format!("read ledger {}: {error}", path.display()))?;
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("invalid ledger {}: {error}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Ledger::default()),
        Err(error) => Err(format!("read ledger {}: {error}", path.display())),
    }
}

/// Hold the ledger's sibling lock across the read, update and atomic replacement.
fn update(
    path: &Path,
    change: impl FnOnce(&mut Ledger) -> Result<Value, String>,
) -> Result<Value, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("create ledger directory: {error}"))?;
    }
    let _guard = atomic::lock(path).map_err(|error| format!("lock ledger: {error}"))?;
    let mut state = load(path)?;
    let result = change(&mut state)?;
    let mut bytes = serde_json::to_vec_pretty(&state).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    atomic::write(path, &bytes).map_err(|error| format!("write ledger: {error}"))?;
    Ok(result)
}

/// Parse command options and return the ledger's JSON response and exit code.
fn execute(args: &[String]) -> Result<(Value, i32, bool), String> {
    const USAGE: &str =
        "usage: plangraph probe-ledger [--state PATH] record|check|credit|dump [OPTIONS]";
    let (state, args) = match args {
        [flag, path, rest @ ..] if flag == "--state" => (Some(path.as_str()), rest),
        [option, rest @ ..] if option.starts_with("--state=") => {
            (option.strip_prefix("--state="), rest)
        }
        _ => (None, args),
    };
    let [verb, options @ ..] = args else {
        return Err(USAGE.into());
    };
    let allowed: &[&str] = match verb.as_str() {
        "record" => &["--leg", "--status", "--reason", "--latency-ms"],
        "check" => &["--leg", "--max-age-hours"],
        "credit" => &["--provider", "--usd"],
        "dump" => &[],
        _ => return Err(USAGE.into()),
    };
    let mut flags = BTreeMap::new();
    let mut options = options.iter().map(String::as_str);
    while let Some(option) = options.next() {
        let (flag, value) = match option.split_once('=') {
            Some(pair) => pair,
            None => (option, options.next().ok_or(USAGE)?),
        };
        if !allowed.contains(&flag) || flags.insert(flag, value).is_some() {
            return Err(format!("unexpected or repeated option {flag}"));
        }
    }
    let required = |flag| {
        flags
            .get(flag)
            .copied()
            .ok_or_else(|| format!("missing {flag}"))
    };
    let path = if let Some(state) = state {
        PathBuf::from(state)
    } else {
        let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
        let root = replay::git(&cwd, &["rev-parse", "--show-toplevel"])?;
        Path::new(root.trim_end()).join("logs/routing/availability.json")
    };
    let now = Utc::now();
    let timestamp = now.to_rfc3339_opts(SecondsFormat::Secs, true);
    let result = match verb.as_str() {
        "record" => {
            let (leg, status, reason) = (
                required("--leg")?,
                required("--status")?,
                required("--reason")?,
            );
            if !matches!(status, "served" | "failed" | "limited") {
                return Err("status must be served|failed|limited".into());
            }
            let latency = flags
                .get("--latency-ms")
                .map(|raw| raw.parse::<i64>())
                .transpose()
                .map_err(|_| "latency must be an integer")?;
            update(&path, |state| {
                let failures = match (status, state.legs.get(leg).and_then(|row| row.get("fails")))
                {
                    ("failed", Some(previous)) => previous
                        .as_u64()
                        .and_then(|n| n.checked_add(1))
                        .ok_or("invalid previous failure count")?,
                    ("failed", None) => 1,
                    _ => 0,
                };
                let mut entry = Map::from_iter([
                    ("status".into(), json!(status)),
                    ("at".into(), json!(timestamp)),
                    ("reason".into(), json!(reason)),
                    ("fails".into(), json!(failures)),
                ]);
                if let Some(latency) = latency {
                    entry.insert("latency_ms".into(), json!(latency));
                }
                state.legs.insert(leg.into(), entry.clone());
                Ok(json!({leg: entry}))
            })?
        }
        "credit" => {
            let provider = required("--provider")?;
            let usd = number(required("--usd")?)?;
            update(&path, |state| {
                let entry = Map::from_iter([
                    ("usd".into(), json!(usd)),
                    ("as_of".into(), json!(timestamp)),
                ]);
                state.credits.insert(provider.into(), entry.clone());
                Ok(json!({provider: entry}))
            })?
        }
        "check" => {
            let leg = required("--leg")?;
            let limit = flags
                .get("--max-age-hours")
                .map(|raw| number(raw))
                .transpose()?;
            let state = load(&path)?;
            let Some(mut entry) = state.legs.get(leg).cloned() else {
                return Ok((json!({"leg": leg, "status": "unknown"}), 2, false));
            };
            let status = entry.get("status");
            let ttl: f64 = if status.and_then(Value::as_str) == Some("served") {
                168.0
            } else {
                24.0
            };
            let fresh = entry
                .get("at")
                .and_then(Value::as_str)
                .and_then(|stamp| DateTime::parse_from_rfc3339(stamp).ok())
                .is_some_and(|at| {
                    (now - at.with_timezone(&Utc)).num_milliseconds() as f64
                        <= limit.map_or(ttl, |limit| ttl.min(limit)) * 3_600_000.0
                });
            if !fresh {
                return Ok((
                    json!({"leg": leg, "status": "stale", "last": status}),
                    2,
                    false,
                ));
            }
            entry.insert("leg".into(), json!(leg));
            Value::Object(entry)
        }
        "dump" => {
            return serde_json::to_value(load(&path)?)
                .map(|value| (value, 0, true))
                .map_err(|error| error.to_string())
        }
        _ => unreachable!(),
    };
    Ok((result, 0, false))
}

/// Validate numbers before serializing them as JSON.
fn number(raw: &str) -> Result<f64, String> {
    raw.parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| "expected a finite number".into())
}

/// Run one availability ledger operation, emitting JSON only for a valid ledger.
pub fn run(args: &[String]) -> i32 {
    match execute(args) {
        Ok((result, code, pretty)) => {
            if pretty {
                println!("{result:#}");
            } else {
                println!("{result}");
            }
            code
        }
        Err(error) => {
            eprintln!("probe-ledger: {error}");
            2
        }
    }
}
