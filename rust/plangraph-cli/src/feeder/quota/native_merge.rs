//! Add the native Codex observations of the writer hosts to the center's quota envelope.
use super::super::Env;
use super::native_observation::{valid_account, WRITE_SWITCH};
use super::{identity, observed, remaining_percent, stamp, stamp_ns, window, Value};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The most any recipient may accept as the age of an observation.
const MAX_LIMIT: i64 = 6 * 3_600;

#[derive(Debug)]
pub(in crate::feeder) struct Composed {
    pub envelope: Value,
    /// The native rows that are new in the envelope.
    pub added: Vec<Value>,
    pub problems: Vec<String>,
}

/// Rebuild one contributed row from its allowed fields; anything else is refused.
fn contributed(row: &Value, account: &str, now: i64) -> Option<Value> {
    let fields = row.as_object()?;
    let allowed = [
        "provider",
        "connection_id",
        "window_key",
        "remaining_percentage",
        "next_reset_at",
        "created_at",
    ];
    if fields.len() != allowed.len() || !allowed.iter().all(|k| fields.contains_key(*k)) {
        return None;
    }
    let key = row["window_key"].as_str()?;
    let numbered = key
        .strip_suffix(['d', 'h', 'm'])
        .is_some_and(|n| !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()));
    let created = row["created_at"].as_str()?;
    let at = chrono::DateTime::parse_from_rfc3339(created).ok()?;
    let left = row["remaining_percentage"].as_f64()?;
    (matches!(row["provider"].as_str(), Some("codex" | "claude"))
        && row["connection_id"] == account
        && (numbered || key == "daily" || key == "weekly")
        && (0.0..=100.0).contains(&left)
        && row["next_reset_at"].as_i64().is_some()
        && at.timestamp() <= now)
        .then(|| row.clone())
}

/// The newest contributed row of each account and window; conflicting ties drop the key.
fn winners(
    natives: &[(String, Value)],
    now: i64,
    problems: &mut Vec<String>,
) -> BTreeMap<(String, String, String), Value> {
    let mut latest: BTreeMap<(String, String, String), (i128, Option<Value>)> = BTreeMap::new();
    for (account, artifact) in natives {
        let rows = artifact["rows"].as_array().and_then(|rows| {
            rows.iter()
                .map(|row| contributed(row, account, now))
                .collect::<Option<Vec<_>>>()
        });
        let Some(rows) = rows else {
            problems.push(format!("contribution of {account}: invalid"));
            continue;
        };
        if rows.is_empty() {
            problems.push(format!("contribution of {account}: empty"));
        }
        for row in rows {
            let (Some(key), Some(at)) = (window(&row), observed(&row).and_then(stamp_ns)) else {
                continue;
            };
            let provider = row["provider"].as_str().unwrap_or_default().to_owned();
            let key = (provider, account.clone(), key.to_owned());
            match latest.get_mut(&key) {
                Some((newest, _)) if at < *newest => {}
                Some((newest, held)) if at == *newest => {
                    if held.as_ref() != Some(&row) {
                        *held = None;
                    }
                }
                _ => {
                    latest.insert(key, (at, Some(row)));
                }
            }
        }
    }
    latest
        .into_iter()
        .filter_map(|((provider, account, key), (_, row))| {
            if row.is_none() {
                problems.push(format!("contribution of {account}: conflicting {key} rows"));
            }
            Some(((provider, account, key), row?))
        })
        .collect()
}

/// Whether a stored row belongs to this provider and account.
fn is_native_of(row: &Value, provider: &str, account: &str) -> bool {
    identity(row) == Some((provider, account))
}

/// Merge the contributions into the DB envelope. `limits` are the smallest and largest
/// observation-age limits of the recipients; with them, a fresh native winner retires the
/// account's other stored windows that every recipient already refuses as too old. Native rows are
/// never retired.
pub(in crate::feeder) fn compose(
    envelope: &Value,
    natives: &[(String, Value)],
    limits: Option<(i64, i64)>,
    now: i64,
) -> Result<Composed, &'static str> {
    let (true, Some(base)) = (
        envelope["observed_at"].as_i64().is_some(),
        envelope["rows"].as_array(),
    ) else {
        return Err("invalid_envelope");
    };
    if !base.iter().all(Value::is_object) {
        return Err("invalid_envelope");
    }
    let mut problems = Vec::new();
    let mut rows = base.clone();
    let mut added = Vec::new();
    let mut fresh: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for ((provider, account, key), row) in winners(natives, now, &mut problems) {
        let same =
            |held: &Value| is_native_of(held, &provider, &account) && window(held) == Some(&key);
        let at = observed(&row).and_then(stamp_ns);
        let newest = rows
            .iter()
            .filter(|held| same(held))
            .filter_map(|held| Some((observed(held).and_then(stamp_ns)?, held)))
            .max_by_key(|(at, _)| *at);
        if let Some((held_at, held)) = newest.filter(|(held_at, _)| Some(*held_at) >= at) {
            if Some(held_at) == at
                && (remaining_percent(held) != remaining_percent(&row)
                    || held["next_reset_at"] != row["next_reset_at"])
            {
                problems.push(format!("contribution of {account}: conflicting {key} rows"));
            }
            continue;
        }
        // A stored row whose time cannot be read stays, so the reader keeps refusing it.
        rows.retain(|held| !same(held) || observed(held).and_then(stamp_ns).is_none());
        let age = observed(&row).and_then(stamp).map(|at| now - at);
        if limits.is_some_and(|(smallest, _)| age.is_some_and(|age| age <= smallest)) {
            fresh.entry((provider, account)).or_default().push(key);
        }
        rows.push(row.clone());
        added.push(row);
    }
    if let Some((_, largest)) = limits {
        rows.retain(|held| {
            added.contains(held)
                || !fresh.iter().any(|((provider, account), keys)| {
                    is_native_of(held, provider, account)
                        && window(held).is_some_and(|key| !keys.iter().any(|k| k == key))
                        && observed(held)
                            .and_then(stamp)
                            .is_some_and(|at| now.saturating_sub(at) > largest)
                })
        });
    }
    let mut envelope = envelope.clone();
    envelope["rows"] = rows.into();
    Ok(Composed {
        envelope,
        added,
        problems,
    })
}

/// The native inputs of a composition, as the command line names them.
#[derive(Default)]
pub(in crate::feeder) struct Inputs {
    natives: Vec<(String, PathBuf)>,
    limits: Option<(i64, i64)>,
}

impl Inputs {
    /// Take `--native ALIAS=FILE` or `--observation-limits SMALLEST:LARGEST`.
    pub(in crate::feeder) fn take(&mut self, flag: &str, value: &str) -> bool {
        match flag {
            "--native" => match value.split_once('=') {
                Some((account, path)) if valid_account(account) && !path.is_empty() => {
                    self.natives.push((account.into(), path.into()));
                    true
                }
                _ => false,
            },
            "--observation-limits" => {
                self.limits = value
                    .split_once(':')
                    .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
                    .filter(|(a, b)| 0 < *a && a <= b && *b <= MAX_LIMIT);
                self.limits.is_some()
            }
            _ => false,
        }
    }

    pub(in crate::feeder) fn is_empty(&self) -> bool {
        self.natives.is_empty()
    }

    /// Read the contributions and merge them; an unreadable one is reported as invalid.
    pub(in crate::feeder) fn compose(
        &self,
        envelope: &Value,
        now: i64,
    ) -> Result<Composed, &'static str> {
        let natives: Vec<_> = self
            .natives
            .iter()
            .map(|(account, path)| (account.clone(), read(path).unwrap_or(Value::Null)))
            .collect();
        compose(envelope, &natives, self.limits, now)
    }
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// `plangraph quota native-merge --envelope FILE --native ALIAS=FILE... [--out FILE]`.
pub(super) fn run(env: &Env, args: &[String]) -> i32 {
    let mut inputs = Inputs::default();
    let (mut envelope, mut out) = (None, None);
    let mut rest = args.iter();
    let mut valid = true;
    while let Some(flag) = rest.next() {
        match (flag.as_str(), rest.next()) {
            ("--envelope", Some(value)) => envelope = Some(PathBuf::from(value)),
            ("--out", Some(value)) => out = Some(PathBuf::from(value)),
            (flag, Some(value)) => valid &= inputs.take(flag, value),
            _ => valid = false,
        }
    }
    let write = env.get(WRITE_SWITCH).is_some_and(|v| v == "1");
    let (Some(envelope), true) = (envelope, valid && !inputs.is_empty()) else {
        eprintln!("usage: plangraph quota native-merge --envelope FILE --native ALIAS=FILE... [--observation-limits SMALLEST:LARGEST] [--out FILE]");
        return 2;
    };
    if write && out.is_none() {
        eprintln!("native quota: the write switch needs --out FILE");
        return 2;
    }
    let composed = read(&envelope)
        .ok_or("invalid_envelope")
        .and_then(|doc| inputs.compose(&doc, chrono::Utc::now().timestamp()));
    let composed = match composed {
        Ok(composed) => composed,
        Err(reason) => {
            eprintln!("native quota: nothing merged: {reason}");
            return 1;
        }
    };
    for problem in &composed.problems {
        eprintln!("native quota: {problem}");
    }
    println!("{}", json!({ "rows": composed.added }));
    let Some(out) = out.filter(|_| write) else {
        eprintln!("native quota: report only, nothing written");
        return 0;
    };
    let bytes = composed.envelope.to_string();
    if pg_worker_core::run::record_io::atomic_write_private_in_existing_dir(&out, bytes.as_bytes())
        .is_err()
    {
        eprintln!("native quota: cannot write the envelope");
        return 1;
    }
    0
}
