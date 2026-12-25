use super::{
    read_input,
    sources::{Source, State},
    timestamp, Arrival, Env, HOUR,
};
use crate::feeder::quota::{observed, stamp_ns};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Inputs {
    records: BTreeMap<String, Value>,
    quota: Option<Value>,
}

#[derive(Default)]
pub(super) struct WriterTime {
    pub running: i64,
    pub measured: i64,
    pub active: i64,
}

pub(super) struct Accepted<'a> {
    pub seconds: i64,
    pub commits: u64,
    pub model: Option<&'a str>,
    pub tokens: Option<u64>,
}

pub(super) fn seconds(value: &Value) -> Option<i64> {
    value
        .as_f64()
        .filter(|n| n.is_finite())
        .map(|n| n as i64)
        .or_else(|| value.as_str().and_then(|text| timestamp(text).ok()))
}

/// The run folders the setting names; an empty value or an empty place in the list names none.
pub(super) fn roots(env: &Env) -> impl Iterator<Item = PathBuf> + '_ {
    env.get("PLANGRAPH_THROUGHPUT_RUNS")
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|path| !path.as_os_str().is_empty())
}

/// Read one run folder's record, with its usage ledger when the collector asks for it.
fn read_record(
    entry: &fs::DirEntry,
    include: &impl Fn(&Value) -> bool,
    with_usage: bool,
) -> Result<Option<(String, Value)>, String> {
    if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
        return Ok(None);
    }
    let path = entry.path().join("record.json");
    if !path.is_file() {
        return Ok(None);
    }
    let mut record = read_input(&path)?;
    let Some(id) = record["run_id"].as_str().map(str::to_owned) else {
        return Ok(None);
    };
    if !include(&record) {
        return Ok(None);
    }
    if record["run_kind"] == "native-codex" {
        if record["origin_receipt"] == true || record["overflow_remote"] == true {
            return Ok(None);
        }
        if with_usage {
            match fs::read_to_string(entry.path().join("ledger.jsonl")) {
                Ok(log) => {
                    let attempts: Vec<Value> = log
                        .lines()
                        .map(serde_json::from_str)
                        .collect::<Result<_, _>>()
                        .map_err(|e| format!("invalid writer ledger: {e}"))?;
                    record["throughput_attempts"] = Value::Array(attempts);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    Ok(Some((id, record)))
}

fn overlap(start: i64, end: i64, hour: i64, cutoff: i64) -> i64 {
    (end.min(cutoff).min(hour + HOUR) - start.max(hour)).max(0)
}

impl Inputs {
    /// Count started review and implement runs for the Keeper project, excluding mirrored receipts.
    pub fn weekly_seats(&self, project: &str, window: &std::ops::Range<i64>) -> (u64, u64) {
        let mut review = 0;
        let mut writer = 0;
        for record in self.records.values().filter(|r| {
            r["origin_receipt"] != true
                && r["overflow_remote"] != true
                && seconds(&r["started"]).is_some_and(|at| window.contains(&at))
                && (r["pid"].as_u64().is_some_and(|pid| pid > 0) || r["served_model"].is_string())
                && r["item_key"]
                    .as_str()
                    .into_iter()
                    .chain(
                        r["item_keys"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str),
                    )
                    .any(|key| {
                        key.split_once(':')
                            .is_some_and(|(owner, _)| owner == project)
                    })
        }) {
            match record["role"].as_str() {
                Some("implement") => writer += 1,
                Some("review") => review += 1,
                _ => {}
            }
        }
        (review, writer)
    }

    pub fn load(env: &Env) -> Result<Self, String> {
        let mut inputs = Self::load_records(env, |_| true, true, Err)?;
        if let Some(path) = env
            .get("PLANGRAPH_THROUGHPUT_QUOTA")
            .filter(|p| !p.is_empty())
        {
            let quota = read_input(Path::new(path))?;
            if !quota.is_array() {
                return Err("quota snapshot must be an array".into());
            }
            inputs.quota = Some(quota);
        }
        Ok(inputs)
    }

    /// Load what a tick can read. A record or source it cannot read is left out and named,
    /// with the age of the newest record as of `now`.
    pub(super) fn load_for_tick(env: &Env, now: i64) -> (Self, [Source; 2]) {
        const RECORDS: &str = "writer_records";
        const QUOTA: &str = "quota";
        let configured = |name| env.get(name).filter(|value: &&String| !value.is_empty());
        let mut broken = false;
        let mut inputs = Self::load_records(
            env,
            |_| true,
            true,
            |_| {
                broken = true;
                Ok(())
            },
        )
        .unwrap_or_default();
        let newest = inputs
            .writers()
            .filter_map(|run| seconds(&run["ended"]).or_else(|| seconds(&run["started"])))
            .max();
        let mut records = if roots(env).next().is_none() {
            Source::new(RECORDS, State::NotSet)
        } else if inputs.writers().next().is_none() {
            Source::new(RECORDS, State::Empty)
        } else {
            Source::aged(RECORDS, newest, now, 86_400)
        };
        if broken {
            records.state = State::Unreadable;
            records.last = newest;
        }
        let quota = match configured("PLANGRAPH_THROUGHPUT_QUOTA") {
            None => Source::new(QUOTA, State::NotSet),
            Some(path) => match read_input(Path::new(path)) {
                Ok(Value::Array(rows)) if rows.is_empty() => Source::new(QUOTA, State::Empty),
                Ok(Value::Array(rows)) => {
                    let newest = rows
                        .iter()
                        .filter_map(|row| stamp_ns(observed(row)?))
                        .filter_map(|ns| i64::try_from(ns.div_euclid(1_000_000_000)).ok())
                        .max();
                    inputs.quota = Some(Value::Array(rows));
                    Source::aged(QUOTA, newest, now, 10_800)
                }
                _ => Source::new(QUOTA, State::Unreadable),
            },
        };
        (inputs, [records, quota])
    }

    /// Read records for the requested cohort without opening each run's usage ledger.
    pub(super) fn for_heads(
        env: &Env,
        heads: &std::collections::BTreeSet<&str>,
    ) -> Result<Self, String> {
        if roots(env).next().is_none() {
            return Err("Spawner run roots are not configured.".into());
        }
        Self::load_records(
            env,
            |record| {
                record["final_head"]
                    .as_str()
                    .is_some_and(|head| heads.contains(head))
            },
            false,
            Err,
        )
    }

    /// Read and deduplicate run records, with usage details when the throughput collector requests them.
    fn load_records(
        env: &Env,
        include: impl Fn(&Value) -> bool,
        with_usage: bool,
        mut failed: impl FnMut(String) -> Result<(), String>,
    ) -> Result<Self, String> {
        let mut inputs = Self::default();
        for path in roots(env) {
            let entries = match fs::read_dir(path) {
                Ok(entries) => entries,
                Err(e) => {
                    failed(format!("cannot read throughput runs: {e}"))?;
                    continue;
                }
            };
            for entry in entries {
                let read = entry
                    .map_err(|e| e.to_string())
                    .and_then(|entry| read_record(&entry, &include, with_usage));
                match read {
                    Ok(Some((id, record))) => {
                        inputs.records.insert(id, record);
                    }
                    Ok(None) => {}
                    Err(error) => failed(error)?,
                }
            }
        }
        Ok(inputs)
    }

    pub(super) fn writers(&self) -> impl Iterator<Item = &Value> {
        self.records.values().filter(|r| {
            r["run_kind"] == "native-codex"
                && r["origin_receipt"] != true
                && r["overflow_remote"] != true
        })
    }

    pub fn writer_time(&self, hour: i64, cutoff: i64) -> BTreeMap<&str, WriterTime> {
        let mut hosts: BTreeMap<&str, WriterTime> = BTreeMap::new();
        for run in self.writers() {
            let Some(host) = run["host"].as_str() else {
                continue;
            };
            let time = hosts.entry(host).or_default();
            let mut attempts = BTreeMap::new();
            for attempt in run["throughput_attempts"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(std::iter::once(run))
            {
                if let Some(start) = seconds(&attempt["started"]) {
                    let end = seconds(&attempt["ended"])
                        .or_else(|| (attempt["status"] == "running").then_some(cutoff));
                    if let Some(end) = end {
                        attempts.insert(start, end);
                    }
                }
            }
            for (start, end) in attempts {
                let duration = overlap(start, end, hour, cutoff);
                time.running += duration;
                if let Some(turns) = run["writer_turns"].as_array() {
                    let mut observed = false;
                    let active = turns
                        .iter()
                        .filter_map(|turn| {
                            let begin = seconds(&turn["started"])?;
                            if !(start..end).contains(&begin) {
                                return None;
                            }
                            observed = true;
                            let finish = seconds(&turn["ended"]).unwrap_or(cutoff).min(end);
                            Some(overlap(begin, finish, hour, cutoff))
                        })
                        .sum::<i64>();
                    if observed {
                        time.measured += duration;
                        time.active += active.min(duration);
                    }
                }
            }
        }
        hosts
    }

    /// One acceptance per verified included part: every ACCEPT of a writer's final head that is a commit the
    /// arrival made reachable, joined to that head, with the commits only that part brought.
    pub fn accepted_parts(&self, arrival: &Arrival) -> Vec<(String, Accepted<'_>)> {
        let mut found: BTreeMap<&str, Accepted<'_>> = BTreeMap::new();
        for run in self.writers() {
            let review = &run["review"];
            let Some(head) = review["head"].as_str() else {
                continue;
            };
            if review["verdict"] != "ACCEPT"
                || run["final_head"] != head
                || !arrival.members.iter().any(|(sha, _)| sha == head)
                || arrival
                    .part_heads
                    .as_ref()
                    .is_some_and(|parts| !parts.iter().any(|part| part == head))
            {
                continue;
            }
            let Some(at) = seconds(&review["accepted_at"]).or_else(|| {
                let reader = self.records.get(review["run_id"].as_str()?)?;
                seconds(&reader["ended"])
            }) else {
                continue;
            };
            let Some(wait) = arrival.at.checked_sub(at).filter(|wait| *wait >= 0) else {
                continue;
            };
            let usage = run["throughput_attempts"].as_array();
            let model = usage.and_then(|rows| rows.first()?.get("model")?.as_str());
            let tokens = usage.zip(model).and_then(|(rows, model)| {
                rows.iter().try_fold(0_u64, |total, row| {
                    if row["model"] != model {
                        return None;
                    }
                    total.checked_add(row["tokens"].as_u64()?)
                })
            });
            let candidate = Accepted {
                seconds: wait,
                commits: 0,
                model,
                tokens,
            };
            match found.get(head) {
                Some(best) if best.seconds <= wait => {}
                _ => {
                    found.insert(head, candidate);
                }
            }
        }
        // Oldest part first: a commit counts for the first part that contains it.
        let parents_of: std::collections::HashMap<&str, &Vec<String>> = arrival
            .members
            .iter()
            .map(|(sha, parents)| (sha.as_str(), parents))
            .collect();
        let mut covered = std::collections::HashSet::new();
        let mut parts = Vec::new();
        for (sha, _) in &arrival.members {
            let Some(mut accepted) = found.remove(sha.as_str()) else {
                continue;
            };
            let mut stack = vec![sha.as_str()];
            let mut own = 0;
            while let Some(next) = stack.pop() {
                let Some(parents) = parents_of.get(next) else {
                    continue;
                };
                if covered.insert(next.to_owned()) {
                    own += 1;
                    stack.extend(parents.iter().map(String::as_str));
                }
            }
            accepted.commits = own;
            parts.push((sha.clone(), accepted));
        }
        parts
    }

    /// Latest quota window of every provider and account at `now`, with its reset; stale readings keep a NULL percentage.
    pub fn quota(&self, now: i64) -> Vec<crate::feeder::quota::Window> {
        self.quota
            .as_ref()
            .map(|data| crate::feeder::quota::windows(data, now, 10_800))
            .unwrap_or_default()
    }

    /// Supply the same source rows to lossless storage as to the hourly projection.
    pub(super) fn quota_rows(&self) -> &[Value] {
        self.quota
            .as_ref()
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }
}
