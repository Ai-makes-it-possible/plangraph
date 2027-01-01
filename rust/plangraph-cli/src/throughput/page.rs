//! Read-only UTC cohorts for the web projection; never export underlying records.

use super::{
    database::{query, table_exists, Db},
    database_path, landings,
    report::accept_source,
    runs::{self, Inputs},
    Env,
};
use pg_worker_core::resource_history::DAY;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
    path::Path,
    time::Duration,
};

// Activated by the subsequent owner-only release cut.
#[cfg(test)]
#[path = "batches.rs"]
mod batches;

#[path = "page_chart.rs"]
mod chart;
pub(crate) use crate::throughput::sources::{sentence, State};
pub(crate) use chart::{Chart, Dimensions, Point};
#[path = "page_merge_time.rs"]
mod merge_time;
#[path = "page_sources.rs"]
mod page_sources;

pub(crate) const COLLECTOR_INACTIVE: &str = "The collector is not running on the controller.";

pub(crate) struct Charts {
    merged: Chart,
    merge_time: Chart,
    items: Chart,
    duration: Chart,
    rounds: Chart,
    ci: Chart,
    tokens: Chart,
}

impl Default for Charts {
    /// Give unconfigured, empty and partial stores a truthful chart with explicit coverage.
    fn default() -> Self {
        Self {
            merge_time: Chart::new("merge_time", "Time to merge", "seconds", "Pull request lookup of queue landings · rows of the old landing program", true, "One value per pull request: ready for review to merged for queue landings, build start to landing for rows of the old landing program."),
            merged: Chart::new("merged", "Merged pull requests", "PRs", "Throughput merge ledger · proved forge associations", false, "Days without a proved merge have no observation. Incomplete memberships can leave additional PRs uncounted."),
            items: Chart::new("items", "Items done", "items", "Throughput hourly · Keeper item closures", false, "Totals cover captured hours only. Uncaptured hours and days are missing."),
            duration: Chart::new("duration", "Start to merge", "seconds", "Throughput merge ledger and spawner native writer records", true, "Mean of matched native writers in the merge cohort. Unmatched or ambiguous writers are missing."),
            rounds: Chart::new("rounds", "Review rounds", "rounds", "Spawner native writer review rounds, with proved merge heads", false, "Totals include recorded rounds for matched writers. Unmatched or ambiguous writers are missing."),
            ci: Chart::new("ci", "CI minutes", "minutes", "Weekly landing metrics · completed tests workflow job attempts", false, "Published UTC weeks are shown as complete intervals, including weeks that overlap the selected span. Daily CI minutes are unavailable."),
            tokens: Chart::new("tokens", "Tokens", "tokens", "Throughput accepted parts · writer attempt ledgers", false, "Totals include measured tokens on accepted parts. Missing usage and unjoined runs leave coverage gaps. Tokens of lasting sessions without a writer record are not measured."),
        }
    }
}

impl Charts {
    /// Give all empty charts an explicit reason when a shared source is unavailable.
    pub(crate) fn unavailable(reason: &'static str) -> Self {
        let mut charts = Self::default();
        charts.explain_empty(reason);
        charts
    }

    /// Set the reason on charts without observations, preserving independent measurements.
    fn explain_empty(&mut self, reason: &'static str) {
        for chart in self.all() {
            if chart.series.is_empty() {
                chart.missing = reason;
            }
        }
    }

    /// Return every chart, including empty ones, in page order.
    pub(crate) fn into_list(self) -> Vec<Chart> {
        vec![
            self.merged,
            self.merge_time,
            self.items,
            self.duration,
            self.rounds,
            self.ci,
            self.tokens,
        ]
    }

    /// Read independent stores in a single read-only SQLite snapshot.
    fn ledger(
        &mut self,
        db: &Connection,
        repo: &str,
        start: i64,
        until: i64,
        scope: &Dimensions,
        scrub: impl Fn(Dimensions) -> Dimensions,
    ) -> BTreeMap<String, i64> {
        // An hour collected without the Keeper snapshot has no item count, not zero.
        let measured = match table_exists(db, "throughput_items_gap") {
            Ok(true) => {
                "AND NOT EXISTS(SELECT 1 FROM throughput_items_gap g
                 WHERE g.repo COLLATE NOCASE=h.repo AND g.bucket=h.bucket)"
            }
            _ => "",
        };
        match query(
            db,
            &format!(
                "SELECT bucket, through, items_closed FROM throughput_hourly h
            WHERE repo COLLATE NOCASE=?1 AND bucket>={start} AND through<={until} {measured} ORDER BY bucket"
            ),
            repo,
        ) {
            Ok(rows) => {
                for row in rows {
                    if let Some((at, cutoff, count)) = row["bucket"]
                        .as_i64()
                        .zip(row["through"].as_i64())
                        .zip(row["items_closed"].as_u64())
                        .map(|((a, b), c)| (a, b, c))
                    {
                        self.items.add(scope.clone(), point(at, count as f64));
                        self.items.through = Some(cutoff);
                    }
                }
            }
            Err(_) => self.items.missing = "The Keeper closure totals could not be read.",
        }
        let mut heads = BTreeMap::new();
        match landings::within(db, repo, start, until) {
            Ok((rows, _gaps)) => {
                let mut prs = BTreeSet::new();
                for row in rows {
                    let Some(at) = row["landed_at"].as_i64() else {
                        continue;
                    };
                    for part in row["parts"].as_array().into_iter().flatten() {
                        if let Some(pr) = part["pr"].as_u64().filter(|pr| *pr > 0) {
                            if prs.insert(pr) {
                                let projects: BTreeSet<_> = part["items"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(Value::as_str)
                                    .filter_map(|key| key.split_once(':'))
                                    .map(|(project, _)| project)
                                    .collect();
                                let project = match projects.len() {
                                    1 => projects.first().map(|project| (*project).to_owned()),
                                    _ => None,
                                };
                                self.merged.add(
                                    scrub(Dimensions {
                                        project,
                                        ..Dimensions::default()
                                    }),
                                    point(at, 1.0),
                                );
                                note(&mut self.merged.through, at);
                            }
                            if let Some(head) = part["head"].as_str() {
                                heads.entry(head.to_owned()).or_insert(at);
                            }
                        }
                    }
                }
            }
            Err(_) => self.merged.missing = "The merge membership ledger could not be read.",
        }
        self.read_merge_time(db, repo, start, until, scope);
        self.read_usage(db, repo, start, until, scrub);
        self.read_ci(db, repo, start, until);
        heads
    }

    /// Join verified final heads to one unambiguous writer with the same accepted review head.
    fn writers<'a>(
        &mut self,
        heads: &BTreeMap<String, i64>,
        records: impl Iterator<Item = &'a Value>,
        dimensions: impl Fn(&Value) -> Dimensions,
    ) {
        let mut matched = BTreeMap::new();
        for record in records {
            let Some(head) = record["final_head"]
                .as_str()
                .filter(|head| heads.contains_key(*head))
            else {
                continue;
            };
            if record["review"]["verdict"] == "ACCEPT" && record["review"]["head"] == head {
                matched
                    .entry(head)
                    .and_modify(|row| *row = None)
                    .or_insert(Some(record));
            }
        }
        for (head, record) in matched {
            let Some(record) = record else { continue };
            let at = heads[head];
            let dimensions = dimensions(record);
            if let Some(seconds) = runs::seconds(&record["started"])
                .and_then(|start| at.checked_sub(start))
                .filter(|n| *n >= 0)
            {
                self.duration
                    .add(dimensions.clone(), point(at, seconds as f64));
                note(&mut self.duration.through, at);
            }
            if let Some(rounds) = record["review_rounds"].as_u64() {
                self.rounds.add(dimensions, point(at, rounds as f64));
                note(&mut self.rounds.through, at);
            }
        }
    }

    /// Keep only the cohort covered by a captured hour and sum measured usage by recorded model.
    fn read_usage(
        &mut self,
        db: &Connection,
        repo: &str,
        start: i64,
        until: i64,
        scrub: impl Fn(Dimensions) -> Dimensions,
    ) {
        let rows = accept_source(db).map_err(|error| error.to_string()).and_then(|source| query(db, &format!(
            "SELECT a.landed,a.model,a.tokens FROM {source} a WHERE a.repo COLLATE NOCASE=?1 AND a.landed>={start}
            AND a.landed<{until} AND a.tokens IS NOT NULL AND EXISTS(
                SELECT 1 FROM throughput_hourly h WHERE h.repo COLLATE NOCASE=a.repo AND h.bucket=(a.landed/3600)*3600 AND a.landed<h.through
            ) ORDER BY a.landed"), repo));
        match rows {
            Ok(rows) => {
                for row in rows {
                    let Some((at, tokens)) = row["landed"].as_i64().zip(row["tokens"].as_u64())
                    else {
                        continue;
                    };
                    self.tokens.add(
                        scrub(Dimensions {
                            model: row["model"].as_str().map(str::to_owned),
                            ..Dimensions::default()
                        }),
                        point(at, tokens as f64),
                    );
                    note(&mut self.tokens.through, at);
                }
            }
            Err(_) => self.tokens.missing = "The accepted-part usage store could not be read.",
        }
    }

    /// Preserve the actual weekly measurement at its interval with no daily allocation.
    fn read_ci(&mut self, db: &Connection, repo: &str, start: i64, until: i64) {
        let rows = query(
            db,
            &format!(
                "SELECT report FROM weekly_five_numbers
            WHERE repo COLLATE NOCASE=?1 AND unixepoch(week_until)>{start} AND unixepoch(week_until)<={until}
            ORDER BY week_until"
            ),
            repo,
        );
        match rows {
            Ok(rows) => {
                for row in rows {
                    let Some(report) = row["report"]
                        .as_str()
                        .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    else {
                        continue;
                    };
                    let date = |key: &str| {
                        report[key]
                            .as_str()
                            .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                            .map(|date| date.and_time(chrono::NaiveTime::MIN).and_utc().timestamp())
                    };
                    let Some((at, end)) = date("since")
                        .zip(date("until"))
                        .filter(|(at, end)| end - at == 7 * DAY)
                    else {
                        continue;
                    };
                    let Some(minutes) =
                        report["metrics"]["cost_per_landed_item"]["ci_job_minutes"].as_u64()
                    else {
                        continue;
                    };
                    self.ci.add(
                        Dimensions::default(),
                        Point {
                            at,
                            value: minutes as f64,
                            samples: 1,
                            until: Some(end),
                        },
                    );
                    note(&mut self.ci.through, end);
                }
            }
            Err(_) => {
                self.ci.missing =
                    "No readable weekly CI minutes store. Daily CI minutes are unavailable."
            }
        }
    }
}

/// Normalize a timestamp to its UTC calendar-day point.
pub(crate) fn point(at: i64, value: f64) -> Point {
    Point {
        at: at.div_euclid(DAY) * DAY,
        value,
        samples: 1,
        until: None,
    }
}

/// Keep the freshest known time per source.
pub(crate) fn note(through: &mut Option<i64>, at: i64) {
    *through = Some(through.unwrap_or(at).max(at));
}

/// Read one collector repository, with a short lock budget so a busy collector does not stall publication.
pub(crate) fn read(
    home: &Path,
    env: &Env,
    repo: &str,
    window: RangeInclusive<i64>,
    scrub: impl Fn(Dimensions) -> Dimensions,
    dimensions: impl Fn(&Value) -> Dimensions,
) -> Charts {
    let mut charts = Charts::default();
    let path = database_path(home, env);
    if matches!(path.try_exists(), Ok(false)) {
        let mut charts = Charts::unavailable(COLLECTOR_INACTIVE);
        // A database that is named but not there is not an unset one.
        let named = env
            .get("PLANGRAPH_LANDING_DB")
            .is_some_and(|path| !path.is_empty());
        charts.name_source(if named {
            "Landing database: unreadable."
        } else {
            "Collector: no source set."
        });
        return charts;
    }
    let result = Db(path)
        .open(OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|connection| {
            connection
                .busy_timeout(Duration::from_millis(150))
                // A file that is no database opens; only a read shows it.
                .and_then(|()| connection.query_row("PRAGMA schema_version", [], |_| Ok(())))
                .map_err(|error| error.to_string())?;
            Ok(connection)
        });
    let heads = match result.and_then(|mut db| {
        let tx = db.transaction().map_err(|error| error.to_string())?;
        let repo = super::repository_move::published_repo(&tx, env, repo)
            .map_err(super::database::database_error)?;
        let heads = charts.ledger(
            &tx,
            repo,
            *window.start(),
            *window.end() + 1,
            &scrub(Dimensions {
                project: env.get("PLANGRAPH_THROUGHPUT_PROJECT").cloned(),
                ..Dimensions::default()
            }),
            scrub,
        );
        if let Some(reason) = page_sources::hourly_empty_reason(&tx, repo) {
            charts.explain_empty(reason);
        }
        charts.read_sources(&tx, repo, chrono::Utc::now().timestamp());
        Ok(heads)
    }) {
        Ok(heads) => heads,
        Err(_) => {
            let mut charts = Charts::unavailable("The landing telemetry database is unavailable.");
            charts.name_source("Landing database: unreadable.");
            return charts;
        }
    };
    if !heads.is_empty() {
        match Inputs::for_heads(env, &heads.keys().map(String::as_str).collect()) {
            Ok(inputs) => charts.writers(&heads, inputs.writers(), dimensions),
            Err(_) => {
                charts.duration.missing =
                    "Spawner run records are unavailable or their roots are not configured.";
                charts.rounds.missing = charts.duration.missing;
            }
        }
    }
    charts
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
