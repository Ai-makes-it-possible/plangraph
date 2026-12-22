//! Bounded, scoped acquisition for the live and offline replay entry points.
use super::{interval, rows};
use crate::land::timeline::{critical_path, Stage};
use crate::{
    feeder::{SlowKeeper, Transport},
    keeper_events::Client,
};
use chrono::{DateTime, Utc};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read},
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Index {
    version: u8,
    repo: Option<String>,
    pub actor: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub traces: Vec<Trace>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Trace {
    pub repo: Option<String>,
    pub batch_key: Option<String>,
    pub train_pr: Option<u64>,
    pub heads: BTreeSet<String>,
    pub receipts: Vec<Reference>,
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(super) struct Reference {
    pub kind: String,
    pub source: String,
    pub id: String,
}

#[derive(Deserialize)]
pub(super) struct Receipt {
    #[serde(flatten)]
    pub reference: Reference,
    #[serde(flatten)]
    pub facts: Value,
}

#[derive(Deserialize)]
pub(super) struct Attempts {
    pub rows: Vec<Value>,
}

#[derive(Deserialize)]
pub(super) struct Envelope {
    version: u8,
    pub repo: String,
    pub index: Index,
    pub landing: BTreeMap<String, Value>,
    pub attempts: Attempts,
    pub receipts: Vec<Receipt>,
}

impl Index {
    /// Limit request fan-out and refuse ambiguous or cross-repository trace scopes.
    fn validate(&self, repo: &str) -> Result<(), String> {
        if self.version != 1
            || self
                .repo
                .as_deref()
                .is_some_and(|value| !value.eq_ignore_ascii_case(repo))
            || self.traces.is_empty()
            || self.traces.len() > 100
            || self
                .traces
                .iter()
                .map(|trace| trace.receipts.len())
                .sum::<usize>()
                > 256
            || self
                .since
                .zip(self.until)
                .is_some_and(|(start, end)| start >= end)
        {
            return Err("invalid landing trace index scope".into());
        }
        let mut keys = BTreeSet::new();
        for trace in &self.traces {
            if trace
                .repo
                .as_deref()
                .is_some_and(|value| !value.eq_ignore_ascii_case(repo))
                || (trace.batch_key.is_none() && trace.train_pr.is_none())
                || trace
                    .batch_key
                    .as_ref()
                    .is_some_and(|key| key.is_empty() || key.len() > 256)
                || trace.train_pr == Some(0)
                || trace.heads.is_empty()
                || trace.heads.len() > 100
                || trace.heads.iter().any(|sha| !head(sha))
                || trace.receipts.len() > 128
                || !keys.insert((trace.batch_key.as_deref(), trace.train_pr))
            {
                return Err("invalid or duplicate landing trace identity".into());
            }
            for reference in &trace.receipts {
                if !matches!(reference.kind.as_str(), "writer" | "stage" | "alert" | "ci")
                    || reference.id.is_empty()
                    || reference.id.len() > 256
                    || reference.source.is_empty()
                    || reference.source.len() > 256
                {
                    return Err("invalid landing receipt reference".into());
                }
            }
        }
        Ok(())
    }
}

/// Recognize exact complete Git heads.
pub(super) fn head(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|c| c.is_ascii_hexdigit())
}

/// Read a bounded standalone JSON value and reject oversized streams.
fn json_input<T: DeserializeOwned>(reader: impl Read, limit: u64) -> Result<T, String> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read telemetry input")?;
    if bytes.len() as u64 > limit {
        return Err("landing telemetry input exceeds limit".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid landing telemetry JSON".into())
}

/// Read versioned facts from stdin or scoped live sources, then validate the same envelope.
pub(super) fn load(
    keeper: &SlowKeeper<'_>,
    repo: &str,
    flags: &[String],
) -> Result<Envelope, String> {
    let valid_component = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    };
    if !repo
        .split_once('/')
        .is_some_and(|(org, name)| valid_component(org) && valid_component(name))
    {
        return Err("landing repository must be OWNER/NAME".into());
    }
    let envelope: Envelope = match flags {
        [fixture] if fixture == "--fixture" => json_input(io::stdin().lock(), 32 << 20)?,
        [flag, path] if flag == "--trace" => live(keeper, repo, Path::new(path))?,
        _ => return Err("landing telemetry requires --trace FILE or --fixture".into()),
    };
    if envelope.version != 1 || !repo.eq_ignore_ascii_case(&envelope.repo) {
        return Err("landing telemetry fixture repository or version mismatch".into());
    }
    envelope.index.validate(repo)?;
    Ok(envelope)
}

/// Resolve a referenced normalized collector export beneath the index directory.
fn receipt(root: &Path, reference: &Reference) -> Result<Vec<Receipt>, String> {
    let path = root.join(&reference.source);
    let Ok(path) = path.canonicalize() else {
        return Ok(Vec::new());
    };
    if !path.starts_with(root) || !path.is_file() {
        return Err("landing receipt source is outside the index directory".into());
    }
    let rows: Vec<Receipt> = json_input(
        File::open(path).map_err(|_| "cannot open landing receipt")?,
        2 << 20,
    )?;
    Ok(rows
        .into_iter()
        .filter(|row| &row.reference == reference)
        .collect())
}

/// Acquire authoritative landing projections and a separate reader's attempt telemetry.
fn live(keeper: &SlowKeeper<'_>, repo: &str, path: &Path) -> Result<Envelope, String> {
    let reader = Client::with_token_file(keeper.env, "PG_TELEMETRY_TOKEN_FILE")
        .map_err(|error| format!("landing telemetry refused: {error}"))?;
    let path = path
        .canonicalize()
        .map_err(|_| "cannot open landing trace index")?;
    let index: Index = json_input(
        File::open(&path).map_err(|_| "cannot open landing trace index")?,
        2 << 20,
    )?;
    index.validate(repo)?;
    let mut landing = BTreeMap::new();
    let mut references = BTreeSet::new();
    for trace in &index.traces {
        let mut batch = trace.batch_key.clone();
        if let Some(pr) = trace.train_pr {
            let show = keeper.call("land", Some(json!({"action":"show","repo":repo,"pr":pr})))?;
            if batch.is_none() {
                batch = show["train"]["batch_key"].as_str().map(ToOwned::to_owned);
            }
            landing.insert(pr.to_string(), show);
        }
        if let Some(batch) = batch {
            if let std::collections::btree_map::Entry::Vacant(entry) = landing.entry(batch) {
                let timeline = keeper.call(
                    "land",
                    Some(json!({"action":"timeline","repo":repo,"batch_key":entry.key()})),
                )?;
                entry.insert(timeline);
            }
        }
        references.extend(trace.receipts.iter());
    }
    let mut receipts = Vec::new();
    for reference in references {
        receipts.extend(receipt(path.parent().unwrap(), reference)?);
    }
    let now = Utc::now();
    let first_writer = receipts
        .iter()
        .filter(|row| row.reference.kind == "writer")
        .filter_map(|row| super::stamp(&row.facts["started_at"]))
        .min();
    let since = index
        .since
        .or(first_writer)
        .unwrap_or(now - chrono::Duration::days(30));
    let seconds = (now - since).num_seconds().max(0) + 60;
    let attempts = reader
        .get(&format!("v1/attempts?scope=telemetry&since={seconds}"))
        .map_err(|error| format!("landing telemetry refused: {error}"))?;
    Ok(Envelope {
        version: 1,
        repo: repo.into(),
        index,
        landing,
        attempts,
        receipts,
    })
}

/// Verify a source's full head against the requested original part heads.
pub(super) fn bound_head(trace: &Trace, value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|head| trace.heads.contains(head))
}

/// Join writer owner receipts only to exact attempt IDs and independently scoped item heads.
pub(super) fn attempts<'a>(
    facts: &Envelope,
    selected: &[&'a Receipt],
    parts: &[&Value],
    trace: &Trace,
    timeline: Option<&Value>,
) -> Result<(usize, Vec<Value>, BTreeSet<&'a str>), String> {
    let mut owners = BTreeMap::new();
    for receipt in selected
        .iter()
        .filter(|receipt| receipt.reference.kind == "writer")
    {
        let row = &receipt.facts;
        let run = row["run_id"]
            .as_str()
            .filter(|run| *run == receipt.reference.id)
            .ok_or("writer receipt run identity mismatch")?;
        let item = row["item_key"]
            .as_str()
            .filter(|item| item.contains(':'))
            .ok_or("writer receipt item identity missing")?;
        let member = parts
            .iter()
            .any(|part| part["head"] == row["head"] && rows(part, "items").any(|key| key == item))
            || timeline.is_some_and(|timeline| {
                rows(timeline, "stages").any(|stage| {
                    stage["repo"]
                        .as_str()
                        .is_some_and(|repo| repo.eq_ignore_ascii_case(&facts.repo))
                        && stage["head"] == row["head"]
                        && stage["batch_key"] == item
                })
            });
        if !bound_head(trace, &row["head"]) || !member {
            return Err("writer receipt item or head mismatch".into());
        }
        if facts
            .index
            .actor
            .as_deref()
            .is_some_and(|actor| row["actor"] != actor)
        {
            continue;
        }
        if owners
            .insert(run, (item, row))
            .is_some_and(|(_, old)| old != row)
        {
            return Err("ambiguous writer owner receipt".into());
        }
    }
    let mut modes = BTreeSet::new();
    let mut joined = Vec::new();
    for (run, (item, owner)) in &owners {
        let mut matches = facts
            .attempts
            .rows
            .iter()
            .filter(|row| row["attempt_id"] == *run);
        let row = matches.next();
        if row.is_some_and(|row| {
            matches.any(|other| other != row)
                || row["role"] != "writer"
                || row["card_key"].as_str().or_else(|| row["item"].as_str()) != Some(item)
                || row["head"]
                    .as_str()
                    .is_some_and(|head| owner["head"] != head)
        }) {
            return Err("ambiguous or inconsistent writer attempt join".into());
        }
        let time = super::stamp(&row.unwrap_or(owner)["started_at"]);
        if facts
            .index
            .since
            .is_some_and(|start| time.is_none_or(|time| time < start))
            || facts
                .index
                .until
                .is_some_and(|end| time.is_none_or(|time| time >= end))
        {
            continue;
        }
        let mode = owner["plan"]["work_mode"]
            .as_str()
            .filter(|mode| matches!(*mode, "batch" | "piecewise"));
        modes.insert(mode.unwrap_or(""));
        let Some(row) = row else {
            continue;
        };
        let usage = ["wall_s", "tokens_in", "tokens_out", "cost"]
            .iter()
            .map(|key| (key.to_string(), row[key].clone()))
            .collect::<serde_json::Map<_, _>>();
        joined.push(json!({"attempt_id":run,"item":item,"head":owner["head"],"work_mode":mode,
            "started_at":row["started_at"],"ended_at":row["ended_at"],"exit_class":row["exit_class"],
            "usage":(!usage.values().all(Value::is_null)).then_some(usage)}));
    }
    if modes.contains("") {
        modes.clear();
    }
    Ok((owners.len(), joined, modes))
}

/// Reuse the timeline path ordering with millisecond units for observed CI jobs.
pub(super) fn ci_path(jobs: &[Value]) -> Vec<Value> {
    let mut grouped = BTreeMap::<(u64, u64, &str), Vec<Stage>>::new();
    for row in jobs {
        let Some((start, end)) = interval(row) else {
            continue;
        };
        let (Some(run), Some(attempt), Some(head)) = (
            row["run_id"].as_u64(),
            row["attempt"].as_u64(),
            row["head"].as_str(),
        ) else {
            continue;
        };
        grouped
            .entry((run, attempt, head))
            .or_default()
            .push(Stage {
                subject: row["job_id"].to_string(),
                head: head.into(),
                stage: row["name"].as_str().unwrap_or("unknown").into(),
                host: String::new(),
                start,
                end,
                result: row["conclusion"].as_str().unwrap_or("unknown").into(),
            });
    }
    grouped.into_iter().map(|((run, attempt, head), values)| json!({
        "run_id":run,"attempt":attempt,"head":head,"jobs":critical_path(&values).iter().map(|job|
            json!({"job_id":job.subject,"name":job.stage,"duration_ms":job.end-job.start})).collect::<Vec<_>>()
    })).collect()
}
