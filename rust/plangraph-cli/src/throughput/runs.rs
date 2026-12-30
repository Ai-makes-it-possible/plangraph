use super::{read_input, timestamp, Arrival, Env};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Inputs {
    records: BTreeMap<String, Value>,
    pub(super) quota: Option<Value>,
    pub(super) sessions: Option<super::run_sessions::Sessions>,
    pub(super) native_sessions: NativeSessions,
    pub(super) record_errors: usize,
}

/// Native duration and token measurements can cover different parts of the same session.
#[derive(Clone, Copy, Default)]
pub(super) struct NativeEvidence {
    pub time: bool,
    pub usage: bool,
}

pub(super) type NativeSessions = BTreeMap<String, NativeEvidence>;

/// A native record with no recorded role uses the original writer-record convention.
pub(super) fn writer_record(run: &Value) -> bool {
    run["role"]
        .as_str()
        .is_none_or(pg_worker_core::resource_history::harness::writer_role)
}

/// Recognize measured token counts, including zero.
fn native_usage(run: &Value) -> bool {
    run["throughput_attempts"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|row| row["tokens"].as_u64().is_some()))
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
    sessions: Vec<String>,
    allow_fallback: bool,
}

impl Accepted<'_> {
    /// Persist one part and claim its private transcript fallback only after its upsert succeeds.
    pub(super) fn write(
        &self,
        db: &rusqlite::Connection,
        statement: &mut rusqlite::Statement<'_>,
        repo: &str,
        head: &str,
        arrival: &Arrival,
        train: bool,
    ) -> rusqlite::Result<()> {
        use rusqlite::params;
        let fallback = if self.allow_fallback && !has_native_acceptance(db, repo, head)? {
            super::session_store::accepted_usage(db, repo, head, &self.sessions)?
        } else {
            None
        };
        let (model, tokens) = fallback
            .as_ref()
            .map_or((self.model, self.tokens), |(_, model, tokens)| {
                (Some(model.as_str()), Some(*tokens))
            });
        if statement.execute(params![
            repo,
            head,
            arrival.sha,
            arrival.at,
            self.seconds,
            model,
            tokens,
            self.commits,
            train
        ])? == 0
        {
            return Ok(());
        }
        if let Some((id, _, _)) = fallback {
            db.execute(
                "INSERT INTO throughput_harness_accept VALUES(?1,?2,?3)
                 ON CONFLICT DO UPDATE SET session_id=excluded.session_id",
                params![repo, id, head],
            )?;
        } else if self.tokens.is_some() {
            db.execute(
                "DELETE FROM throughput_harness_accept WHERE repo=?1 AND head=?2",
                params![repo, head],
            )?;
            for id in &self.sessions {
                db.execute(
                    "UPDATE throughput_accept_part SET tokens=NULL,model=NULL
                     WHERE repo COLLATE NOCASE=?1 AND head!=?3 AND head=(
                       SELECT head FROM throughput_harness_accept WHERE repo=?1 AND session_id=?2)",
                    params![repo, id, head],
                )?;
                db.execute(
                    "DELETE FROM throughput_harness_accept WHERE repo=?1 AND session_id=?2",
                    params![repo, id],
                )?;
            }
        }
        Ok(())
    }
}

/// Preserve a measured acceptance if a replay can only supply a transcript estimate.
fn has_native_acceptance(
    db: &rusqlite::Connection,
    repo: &str,
    head: &str,
) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM throughput_accept_part p WHERE p.repo COLLATE NOCASE=?1
            AND p.head=?2 AND p.tokens IS NOT NULL AND p.legacy=0)
         AND NOT EXISTS(SELECT 1 FROM throughput_harness_accept WHERE repo=?1 AND head=?2)",
        rusqlite::params![repo, head],
        |row| row.get(0),
    )
}

/// Read integer epoch seconds or an RFC3339 timestamp from a run record.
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

impl Inputs {
    /// Join native run evidence on each known binding, keeping its independent coverage bits.
    pub(super) fn index_native_sessions(&mut self, now: i64) {
        let mut native = NativeSessions::new();
        for run in self.writers().filter(|run| writer_record(run)) {
            let time = run["host"].is_string()
                && super::database_hours::writer_intervals(run, now)
                    .iter()
                    .any(|(start, stop)| start < stop);
            let usage = native_usage(run);
            for id in super::run_sessions::session_tags(run) {
                let evidence = native.entry(id).or_default();
                evidence.time |= time;
                evidence.usage |= usage;
            }
        }
        self.native_sessions = native;
    }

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

    /// Read records for the requested cohort without opening each run's usage ledger.
    pub(super) fn for_heads(
        env: &Env,
        heads: &std::collections::BTreeSet<&str>,
    ) -> Result<Self, String> {
        if roots(env).next().is_none() {
            return Err("Spawner run roots are not configured.".into());
        }
        let mut first_error = None;
        let inputs = Self::load_records(
            env,
            |record| {
                record["final_head"]
                    .as_str()
                    .is_some_and(|head| heads.contains(head))
            },
            false,
            |error| {
                first_error.get_or_insert(error);
                Ok(())
            },
        )?;
        match first_error.filter(|_| inputs.records.is_empty()) {
            Some(error) => Err(error),
            None => Ok(inputs),
        }
    }

    /// Read and deduplicate run records, with usage details when the throughput collector requests them.
    pub(super) fn load_records(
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
                    inputs.record_errors += 1;
                    failed(format!("cannot read throughput runs: {e}"))?;
                    continue;
                }
            };
            for entry in entries {
                let read = entry.map_err(|e| e.to_string()).and_then(|entry| {
                    super::run_sources::read_record(&entry, &include, with_usage, |error| {
                        inputs.record_errors += 1;
                        failed(error)
                    })
                });
                match read {
                    Ok(Some((id, mut record))) => {
                        if let Some(prior) = inputs
                            .records
                            .get(&id)
                            .filter(|prior| native_usage(prior) && !native_usage(&record))
                        {
                            record["throughput_attempts"] = prior["throughput_attempts"].clone();
                        }
                        inputs.records.insert(id, record);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        inputs.record_errors += 1;
                        failed(error)?;
                    }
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

    /// One acceptance per verified included part: every ACCEPT of a writer's final head that is a commit the
    /// arrival made reachable, joined to that head, with the commits only that part brought.
    pub fn accepted_parts(&self, arrival: &Arrival) -> Vec<(String, Accepted<'_>)> {
        let mut found: BTreeMap<&str, Accepted<'_>> = BTreeMap::new();
        for run in self.writers().filter(|run| writer_record(run)) {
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
                sessions: super::run_sessions::session_tags(run).collect(),
                allow_fallback: !native_usage(run),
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

    /// Latest quota window of each provider and account, with stale readings left unknown.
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
