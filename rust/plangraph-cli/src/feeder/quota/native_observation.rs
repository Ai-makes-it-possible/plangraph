//! Project native Codex events into quota rows and compose the center snapshot.
use super::{identity, observed, stamp, stamp_ns, unix_nanos, window};
use chrono::{DateTime, SecondsFormat, Utc};
use pg_worker_core::run::record_io::atomic_write_private_in_existing_dir;
use serde::de::{value::MapAccessDeserializer, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::time::{Duration, Instant};

const SCAN_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RECORD_BYTES: u64 = 16 * 1024 * 1024;
const SECOND_NS: i128 = 1_000_000_000;
type Reason = &'static str;

#[derive(Deserialize)]
struct Event<P> {
    timestamp: Option<Value>,
    payload: Option<Payload<P>>,
    rate_limits: Option<Limits<P>>,
}

#[derive(Deserialize)]
struct Payload<P> {
    rate_limits: Option<Limits<P>>,
}

#[derive(Deserialize)]
struct Limits<P> {
    limit_id: Option<String>,
    primary: Option<P>,
}

#[derive(Deserialize, PartialEq)]
struct Primary {
    used_percent: Option<Value>,
    window_minutes: Option<Value>,
    resets_at: Option<Value>,
}

struct PrimaryObject(Primary);

impl<'de> Deserialize<'de> for PrimaryObject {
    /// Decode named primary fields only when the wire value is an object.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object;

        impl<'de> Visitor<'de> for Object {
            type Value = PrimaryObject;

            /// Describe the expected JSON shape to serde.
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a primary quota window object")
            }

            /// Skip unused keys while decoding the primary quota fields.
            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                Primary::deserialize(MapAccessDeserializer::new(map)).map(PrimaryObject)
            }
        }
        deserializer.deserialize_map(Object)
    }
}

/// The newest instant and its reading, with conflicting readings marked absent.
type Latest<T> = Option<(i128, Option<T>)>;

/// Collapse identical readings at the same instant and flag conflicting ties.
fn offer<T: PartialEq>(latest: &mut Latest<T>, at: i128, reading: T) {
    match latest {
        Some((old, saved)) if at <= *old => {
            if at == *old && saved.as_ref() != Some(&reading) {
                *saved = None;
            }
        }
        _ => *latest = Some((at, Some(reading))),
    }
}

/// Represent a positive duration in the quota reader's canonical window format.
fn window_key(minutes: i64) -> Option<String> {
    minutes.checked_mul(60).filter(|seconds| *seconds > 0)?;
    Some(match minutes {
        1440 => "daily".into(),
        10080 => "weekly".into(),
        n if n % 1440 == 0 => format!("{}d", n / 1440),
        n if n % 60 == 0 => format!("{}h", n / 60),
        n => format!("{n}m"),
    })
}

/// Decode a duration to check that a host supplied a canonical window key.
fn window_minutes(key: &str) -> Option<i64> {
    match key {
        "daily" => Some(1440),
        "weekly" => Some(10080),
        _ => [("d", 1440), ("h", 60), ("m", 1)]
            .into_iter()
            .find_map(|(unit, factor)| {
                key.strip_suffix(unit)?
                    .parse::<i64>()
                    .ok()?
                    .checked_mul(factor)
            }),
    }
}

/// Construct a row using only the authorized primary-window fields.
fn row(account: Option<&str>, key: &str, at: i128, left: f64, reset: i64) -> Option<Value> {
    let seconds = i64::try_from(at.div_euclid(SECOND_NS)).ok()?;
    let timestamp = DateTime::from_timestamp(seconds, at.rem_euclid(SECOND_NS) as u32)?;
    DateTime::from_timestamp(reset, 0)?;
    if !(0.0..=100.0).contains(&left) || i128::from(reset) * SECOND_NS <= at {
        return None;
    }
    let mut result = json!({
        "provider": "codex", "window_key": key,
        "created_at": timestamp.to_rfc3339_opts(SecondsFormat::AutoSi, true),
        "remaining_percentage": left, "next_reset_at": reset
    });
    if let Some(account) = account {
        result["connection_id"] = json!(account);
    }
    Some(result)
}

impl Primary {
    /// Validate the latest event's primary reading before projecting it.
    fn project(self, account: Option<&str>, at: i128) -> Option<Value> {
        let key = window_key(self.window_minutes?.as_i64()?)?;
        let used = self
            .used_percent?
            .as_f64()
            .filter(|used| (0.0..=100.0).contains(used))?;
        row(account, &key, at, 100.0 - used, self.resets_at?.as_i64()?)
    }
}

/// Avoid following a rollout link or blocking on a replaced nonregular entry.
fn open_regular(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    crate::atomic::regular(path)?;
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected regular file"));
    }
    Ok(file)
}

#[derive(Default)]
struct Scan {
    latest: Latest<Option<Primary>>,
    partial: bool,
}

impl Scan {
    /// A malformed reading still participates in ordering if its event is identifiable.
    fn event<P>(
        &mut self,
        event: Event<P>,
        project: impl Fn(P) -> Option<Primary>,
    ) -> Result<(), Reason> {
        for limit in [event.rate_limits, event.payload.and_then(|p| p.rate_limits)]
            .into_iter()
            .flatten()
            .filter(|limit| limit.limit_id.as_deref() == Some("codex"))
        {
            let at = event
                .timestamp
                .as_ref()
                .and_then(stamp_ns)
                .ok_or("invalid_timestamp")?;
            offer(&mut self.latest, at, limit.primary.and_then(&project));
        }
        Ok(())
    }

    /// Read complete JSONL records with a fixed memory and time bound.
    fn file(&mut self, path: &Path, end: Instant) -> Result<(), Reason> {
        let mut reader = BufReader::new(open_regular(path).map_err(|_| "incomplete_scan")?);
        let mut line = Vec::new();
        while reader
            .by_ref()
            .take(MAX_RECORD_BYTES + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| "incomplete_scan")?
            != 0
        {
            if Instant::now() >= end {
                return Err("scan_deadline");
            }
            if line.len() as u64 > MAX_RECORD_BYTES {
                return Err("incomplete_scan");
            }
            if line.last() != Some(&b'\n') {
                self.partial = true;
                return Ok(());
            }
            match serde_json::from_slice::<Event<PrimaryObject>>(&line) {
                Ok(event) => self.event(event, |primary| Some(primary.0))?,
                Err(_) => {
                    let header: Event<IgnoredAny> =
                        serde_json::from_slice(&line).map_err(|_| "malformed_session")?;
                    self.event(header, |_| None)?;
                }
            }
            line.clear();
        }
        Ok(())
    }

    /// Traverse root rollouts and the date shards without following directory links.
    fn walk(&mut self, path: &Path, depth: usize, end: Instant) -> Result<(), Reason> {
        let entries = fs::read_dir(path).map_err(|_| "incomplete_scan")?;
        for entry in entries {
            if Instant::now() >= end {
                return Err("scan_deadline");
            }
            let entry = entry.map_err(|_| "incomplete_scan")?;
            let kind = entry.file_type().map_err(|_| "incomplete_scan")?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let widths = [4, 2, 2];
            if kind.is_dir()
                && widths.get(depth) == Some(&name.len())
                && name.bytes().all(|b| b.is_ascii_digit())
            {
                self.walk(&entry.path(), depth + 1, end)?;
            } else if kind.is_file()
                && (depth == 0 || depth == widths.len())
                && name.ends_with(".jsonl")
            {
                self.file(&entry.path(), end)?;
            }
        }
        Ok(())
    }
}

/// Return a single allowlisted row or a fixed, safe diagnostic.
fn observe(root: &Path, account: Option<&str>) -> Result<Value, Reason> {
    match fs::symlink_metadata(root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err("missing_sessions"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err("missing_sessions"),
        Err(_) => return Err("incomplete_scan"),
    }
    let mut scan = Scan::default();
    let end = Instant::now() + SCAN_TIMEOUT;
    scan.walk(root, 0, end)?;
    if Instant::now() >= end {
        return Err("scan_deadline");
    }
    let (at, reading) = scan.latest.ok_or(if scan.partial {
        "incomplete_scan"
    } else {
        "no_codex_event"
    })?;
    let primary = reading.ok_or("ambiguous_observation")?;
    if at > unix_nanos(Utc::now()) {
        return Err("future_observation");
    }
    primary
        .and_then(|primary| primary.project(account, at))
        .ok_or("invalid_primary")
}

/// Decode only a single approved host contribution and rebuild its row.
fn host_row(path: &Path, account: &str, now: DateTime<Utc>) -> Option<Value> {
    let file = open_regular(path).ok()?;
    let mut bytes = Vec::new();
    const MAX_ARTIFACT: u64 = 64 * 1024;
    let count = file.take(MAX_ARTIFACT + 1).read_to_end(&mut bytes).ok()?;
    (count as u64 <= MAX_ARTIFACT).then_some(())?;
    let [input]: [Value; 1] = serde_json::from_slice(&bytes).ok()?;
    if input["provider"] != "codex" || input["connection_id"].as_str()? != account {
        return None;
    }
    let key = window(&input)?;
    (window_key(window_minutes(key)?)? == key).then_some(())?;
    let at = unix_nanos(
        DateTime::parse_from_rfc3339(input["created_at"].as_str()?)
            .ok()?
            .to_utc(),
    );
    (at <= unix_nanos(now)).then_some(())?;
    row(
        Some(account),
        key,
        at,
        input["remaining_percentage"].as_f64()?,
        input["next_reset_at"].as_i64()?,
    )
}

/// Group a Codex row by the existing quota account and window identity.
fn codex_key(row: &Value) -> Option<(&str, &str)> {
    let ("codex", account) = identity(row)? else {
        return None;
    };
    Some((account, window(row)?))
}

/// Overlay approved native rows, retaining DB evidence unless a native row wins its window.
pub(super) fn compose(
    mut base: Value,
    hosts: Vec<Value>,
    now: DateTime<Utc>,
    limits: Option<(i64, i64)>,
) -> Result<Value, Reason> {
    base["observed_at"]
        .as_i64()
        .filter(|at| *at >= 0)
        .ok_or("invalid_base_envelope")?;
    let rows = base["rows"]
        .as_array_mut()
        .filter(|rows| rows.iter().all(Value::is_object))
        .ok_or("invalid_base_envelope")?;
    let mut candidates = BTreeMap::new();
    for native in &hosts {
        if let Some((key, at)) = codex_key(native).zip(observed(native).and_then(stamp_ns)) {
            offer(candidates.entry(key).or_default(), at, native);
        }
    }
    let candidates: BTreeMap<_, _> = candidates
        .into_iter()
        .filter_map(|(key, latest)| {
            let (at, reading) = latest?;
            let peers = rows.iter().filter(|db| codex_key(db) == Some(key));
            let mut conflict = reading.is_none();
            let mut db_wins = false;
            for db in peers {
                let db_at = observed(db).and_then(stamp_ns);
                conflict |= db_at == Some(at) && reading != Some(db);
                db_wins |= db_at.is_none_or(|db_at| db_at > at);
            }
            if conflict {
                eprintln!("native quota: ambiguous_observation");
            }
            (!conflict && !db_wins).then_some((key, reading?))
        })
        .collect();
    let age = |row: &Value| {
        let at = observed(row)?;
        (stamp_ns(at)? <= unix_nanos(now)).then_some(now.timestamp().saturating_sub(stamp(at)?))
    };
    let (min, max) = limits.unwrap_or((0, i64::MAX));
    let fresh_accounts: BTreeSet<_> = candidates
        .iter()
        .filter_map(|(&(account, _), &row)| (age(row)? <= min).then_some(account))
        .collect();
    rows.retain(|db| {
        let Some(key) = codex_key(db) else {
            return true;
        };
        !candidates.contains_key(&key)
            && !(fresh_accounts.contains(key.0) && age(db).is_some_and(|age| age > max))
    });
    rows.extend(candidates.into_values().cloned());
    Ok(base)
}

#[derive(Default)]
struct Options<'a> {
    account: Option<&'a str>,
    base: Option<&'a Path>,
    hosts: Vec<(&'a str, &'a Path)>,
    limits: Option<(i64, i64)>,
    write: Option<&'a Path>,
}

/// Parse the explicit destination, authority bindings and optional recipient limits.
fn options(args: &[String], merge: bool) -> Option<Options<'_>> {
    let mut opts = Options::default();
    let mut args = args.iter().map(String::as_str);
    let alias = |s: &str| !s.trim().is_empty() && !s.chars().any(char::is_control);
    while let Some(flag) = args.next() {
        let value = args.next()?;
        match flag {
            "--write" if opts.write.is_none() => opts.write = Some(Path::new(value)),
            "--account" if !merge && opts.account.is_none() && alias(value) => {
                opts.account = Some(value)
            }
            "--base" if merge && opts.base.is_none() => opts.base = Some(Path::new(value)),
            "--input" if merge && alias(value) => opts.hosts.push((value, Path::new(args.next()?))),
            "--age-limits" if merge && opts.limits.is_none() => {
                let min: i64 = value.parse().ok()?;
                let max = args.next()?.parse().ok()?;
                if min < 0 || max < min {
                    return None;
                }
                opts.limits = Some((min, max));
            }
            _ => return None,
        }
    }
    (!merge || opts.base.is_some()).then_some(opts)
}

/// Read the base once and gather individually validated inputs for the current tick.
fn merge(base: &Path, opts: &Options<'_>) -> Result<Value, Reason> {
    let base = open_regular(base)
        .ok()
        .and_then(|f| serde_json::from_reader(f).ok())
        .ok_or("invalid_base_envelope")?;
    let now = Utc::now();
    let mut rows = Vec::new();
    for (index, (account, path)) in opts.hosts.iter().enumerate() {
        match host_row(path, account, now) {
            Some(row) => rows.push(row),
            None => eprintln!(
                "native quota: invalid_host_contribution input {}",
                index + 1
            ),
        }
    }
    compose(base, rows, now, opts.limits)
}

/// Handle the report and explicit write modes of the native quota commands.
pub(super) fn run(command: &str, args: &[String]) -> i32 {
    let Some(opts) = options(args, command == "native-merge") else {
        eprintln!("usage: plangraph quota native-observe [--account ALIAS] [--write PATH] | native-merge --base PATH [--input ALIAS PATH]... [--age-limits MIN MAX] [--write PATH]");
        return 2;
    };
    let result = if let Some(base) = opts.base {
        merge(base, &opts)
    } else {
        if opts.account.is_none() {
            eprintln!("native quota: missing_account_binding");
            if opts.write.is_some() {
                println!("[]");
                return 1;
            }
        }
        std::env::home_dir()
            .ok_or("missing_sessions")
            .and_then(|home| observe(&home.join(".codex/sessions"), opts.account))
            .map(|row| json!([row]))
    };
    let document = match result {
        Ok(doc) => doc,
        Err(reason) => {
            eprintln!("native quota: {reason}");
            if opts.base.is_none() {
                println!("[]");
            }
            return i32::from(opts.base.is_some() || opts.write.is_some());
        }
    };
    let bytes = format!("{document}\n");
    if opts
        .write
        .is_some_and(|dest| atomic_write_private_in_existing_dir(dest, bytes.as_bytes()).is_err())
    {
        eprintln!("native quota: publication_failed");
        return 1;
    }
    print!("{bytes}");
    0
}
