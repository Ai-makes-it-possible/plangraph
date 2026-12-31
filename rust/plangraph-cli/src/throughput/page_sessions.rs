//! Project observed session usage and closed writer starts without exposing attribution evidence.
use super::*;
use pg_worker_core::resource_history::harness::{self, Session};
use serde::Deserialize;

pub(super) struct Stored {
    host: String,
    row: Session,
    closed: Option<i64>,
    usage: Vec<Usage>,
    missing_tokens: bool,
    projected: bool,
    charged: Option<u64>,
    legacy_replaced: bool,
}

#[derive(Deserialize)]
struct Summary {
    #[serde(flatten)]
    row: Session,
    projection: Option<Projection>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Projection {
    settled: Option<bool>,
    usage: Option<Vec<Usage>>,
}

#[derive(Deserialize)]
struct Usage {
    at: i64,
    host: String,
    model: Option<String>,
    role: Option<String>,
    project: Option<String>,
    #[serde(default)]
    writer: bool,
    tokens: u64,
}

/// Read one attributable project from its session's stored item key.
fn session_project(row: &Session) -> Option<String> {
    let (project, _) = row.item.as_deref()?.split_once(':')?;
    Some(project.to_owned())
}

impl Charts {
    /// Read attribution and coverage in the same SQLite snapshot as the merge cohort.
    pub(super) fn read_sessions(
        &mut self,
        db: &Connection,
        repo: &str,
        window: &RangeInclusive<i64>,
    ) -> Vec<Stored> {
        if let Ok(false) = table_exists(db, "throughput_harness_session") {
            return Vec::new();
        }
        let rows = stored(db, repo, window);
        if rows.is_err() {
            self.session_gap("Stored harness sessions could not be read.");
        }
        let mut bad = 0;
        let mut skipped = 0;
        let mut seen = BTreeSet::new();
        let sessions = rows
            .unwrap_or_default()
            .into_iter()
            .filter_map(|record| {
                let Some(Summary { row, projection }) = record["summary"]
                    .as_str()
                    .and_then(|summary| serde_json::from_str::<Summary>(summary).ok())
                else {
                    bad += 1;
                    return None;
                };
                let Some(row) = harness::sanitize(row)
                    .filter(|row| Some(row.id.as_str()) == record["session_id"].as_str())
                else {
                    bad += 1;
                    return None;
                };
                let Some(last) = row
                    .last
                    .filter(|last| record["day"].as_i64() == Some(last.div_euclid(DAY) * DAY))
                else {
                    bad += 1;
                    return None;
                };
                if !seen.insert(row.id.clone()) {
                    return None;
                }
                let closed = row.closed_at(*window.end());
                let closed_in_window = closed.is_some_and(|at| window.contains(&at));
                if window.contains(&last) {
                    skipped += usize::from(row.skipped_lines > 0);
                }
                let projected = projection.is_some();
                let projection = projection.unwrap_or_default();
                let settled = projection.settled.unwrap_or(closed.is_some());
                let host = record["host"].as_str().unwrap_or_default().to_owned();
                let tokens = record["tokens"]
                    .as_u64()
                    .or_else(|| record["tokens"].as_str()?.parse().ok());
                let usage = projection.usage.unwrap_or_else(|| {
                    tokens
                        .into_iter()
                        .map(|tokens| Usage {
                            at: last,
                            host: host.clone(),
                            model: row.model.clone(),
                            role: row.role.clone(),
                            project: session_project(&row),
                            writer: row.role.as_deref().is_some_and(harness::writer_role),
                            tokens,
                        })
                        .collect()
                });
                Some(Stored {
                    host,
                    closed,
                    usage,
                    missing_tokens: settled && closed_in_window && tokens.is_none(),
                    projected,
                    charged: record["charged"].as_u64(),
                    legacy_replaced: record["replaced"].as_u64().is_some(),
                    row,
                })
            })
            .collect();
        if bad > 0 {
            self.session_gap(&format!(
                "Stored harness session rows with invalid measurements: {bad}."
            ));
        }
        if skipped > 0 {
            self.session_gap(&format!(
                "Stored harness sessions with skipped transcript lines: {skipped}."
            ));
        }
        self.session_coverage(db, repo);
        sessions
    }

    /// Preserve aggregate source diagnostics without publishing host-level coverage details.
    fn session_coverage(&mut self, db: &Connection, repo: &str) {
        if table_exists(db, "throughput_harness_replaced").unwrap_or_default()
            && matches!(
                super::super::repository_move::keyed_replacements(db),
                Ok(false)
            )
            && query(
                db,
                "SELECT 1 FROM throughput_harness_replaced WHERE repo COLLATE NOCASE=?1 LIMIT 1",
                repo,
            )
            .is_ok_and(|rows| !rows.is_empty())
        {
            self.tokens
                .explain("Legacy harness replacement evidence cannot be verified.");
        }
        if !matches!(table_exists(db, "throughput_harness_coverage"), Ok(true)) {
            return;
        }
        let Ok(rows) = query(
            db,
            "SELECT unknown,skipped,gaps FROM throughput_harness_coverage WHERE repo COLLATE NOCASE=?1",
            repo,
        ) else {
            self.session_gap("Harness collection coverage could not be read.");
            return;
        };
        if let Some(row) = rows.first() {
            self.session_host_coverage(&row["gaps"]);
            for (key, label) in [
                ("unknown", "Harness sessions without repository attribution"),
                (
                    "skipped",
                    "Transcript lines skipped by the harness collector",
                ),
            ] {
                if let Some(count) = row[key].as_u64().filter(|count| *count > 0) {
                    self.session_gap(&format!("{label}: {count}."));
                }
            }
        }
    }

    /// Release only counts and fixed descriptions, including for an unrecognized host failure.
    fn session_host_coverage(&mut self, gaps: &Value) {
        if gaps.is_null() {
            return;
        }
        let Some(hosts) = gaps.as_str().and_then(|text| {
            serde_json::from_str::<BTreeMap<String, harness::Coverage>>(text).ok()
        }) else {
            self.session_gap("Stored harness host coverage could not be read.");
            return;
        };
        let mut incomplete = 0;
        let mut reasons = BTreeMap::new();
        for coverage in hosts.values() {
            if coverage.complete
                && coverage.scan_errors == 0
                && coverage.backlog == 0
                && coverage.skipped_lines == 0
                && coverage.reason.is_none()
            {
                continue;
            }
            incomplete += 1;
            if coverage.scan_errors > 0 {
                *reasons
                    .entry("Hosts with transcript scan errors")
                    .or_insert(0) += 1;
            }
            if coverage.backlog > 0 {
                *reasons
                    .entry("Hosts with pending session summaries")
                    .or_insert(0) += 1;
            }
            let label = match coverage.reason.as_deref() {
                Some("timeout") => "Host replies timed out",
                Some("missing" | "missing_page") => "Hosts without a session reply",
                Some("denied" | "unreadable" | "host_unreadable" | "invalid") => {
                    "Hosts with an unusable session reply"
                }
                Some("roles_unavailable") => "Hosts without role evidence",
                Some(
                    "scan_incomplete"
                    | "checkpoint_unavailable"
                    | "checkpoint_rebuilt"
                    | "checkpoint_limit"
                    | "inbox_rebuilt",
                ) => "Hosts with an incomplete session scan",
                _ if coverage.scan_errors > 0
                    || coverage.backlog > 0
                    || coverage.skipped_lines > 0 =>
                {
                    continue
                }
                _ => "Hosts with unspecified coverage gaps",
            };
            *reasons.entry(label).or_insert(0) += 1;
        }
        if incomplete > 0 {
            self.session_gap(&format!(
                "Incomplete harness host coverage: {incomplete} of {} hosts.",
                hosts.len()
            ));
            for (reason, count) in reasons {
                self.session_gap(&format!("{reason}: {count}."));
            }
        }
    }

    /// Publish observed usage and one unambiguous start per landing that lacks a native duration.
    pub(super) fn add_sessions(
        &mut self,
        cohort: &Cohort,
        sessions: Vec<Stored>,
        native: &writers::Native,
        window: &RangeInclusive<i64>,
        scrub: &impl Fn(Dimensions) -> Dimensions,
        dimensions: &impl Fn(&Value) -> Dimensions,
    ) {
        let mut missing_tokens = 0;
        let mut overlap_unverified = false;
        let mut candidates = BTreeMap::new();
        for session in sessions {
            let row = &session.row;
            let native_plotted = native.measured_sessions.contains(&row.id);
            if !session.legacy_replaced {
                missing_tokens += usize::from(
                    session.missing_tokens && session.charged.is_none() && !native_plotted,
                );
                overlap_unverified |= !native_plotted
                    && session.charged.is_none()
                    && session.usage.iter().any(|usage| {
                        window.contains(&usage.at) && (!session.projected || usage.writer)
                    });
                self.session_tokens(&session, native_plotted, window, scrub, dimensions);
            }
            if let Some((pr, part, started)) = session
                .closed
                .and_then(|_| writer_match(cohort, row))
                .filter(|(pr, _, _)| !native.durations.contains(pr))
            {
                let dim = scrub(Dimensions {
                    project: part.project.clone().or_else(|| session_project(row)),
                    model: row.model.clone(),
                    computer: dimensions(&serde_json::json!({"host": session.host})).computer,
                    ..Dimensions::default()
                });
                candidates
                    .entry(pr)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some((dim, started)));
            }
        }
        let mut missing_duration = 0;
        for (&pr, part) in &cohort.parts {
            if let Some(Some((dim, start))) = candidates.remove(&pr) {
                self.duration
                    .add(dim, point(part.at, (part.at - start) as f64));
                note(&mut self.duration.through, part.at);
            } else {
                missing_duration += usize::from(!native.durations.contains(&pr));
            }
        }
        if missing_tokens > 0 {
            self.tokens.explain(&format!(
                "Closed harness sessions without recorded tokens: {missing_tokens}."
            ));
        }
        if overlap_unverified && native.unlinked_usage > 0 {
            self.tokens.explain(&format!(
                "Accepted measurements without a recoverable writer identity for overlap checks: {}.",
                native.unlinked_usage
            ));
        }
        if missing_duration > 0 {
            self.duration.explain(&format!(
                "Landed pull requests without an unambiguous writer start: {missing_duration}."
            ));
        }
    }

    /// Publish observed increments. A linked transcript charge consumes only its measured prefix.
    fn session_tokens(
        &mut self,
        session: &Stored,
        native_plotted: bool,
        window: &RangeInclusive<i64>,
        scrub: &impl Fn(Dimensions) -> Dimensions,
        dimensions: &impl Fn(&Value) -> Dimensions,
    ) {
        let mut totals = BTreeMap::<_, f64>::new();
        let mut charged = session.charged.unwrap_or_default();
        for usage in &session.usage {
            let writer_role = usage.role.as_deref().is_some_and(harness::writer_role);
            let mut tokens = usage.tokens;
            if session.charged.is_some() && writer_role {
                let covered = charged.min(tokens);
                charged -= covered;
                tokens -= covered;
                if tokens == 0 {
                    continue;
                }
            } else if session.charged.is_none()
                && native_plotted
                && (usage.writer || writer_role || !session.projected && usage.role.is_none())
            {
                continue;
            }
            if !window.contains(&usage.at) {
                continue;
            }
            let day = usage.at.div_euclid(DAY) * DAY;
            let dim = scrub(Dimensions {
                project: usage
                    .project
                    .clone()
                    .filter(|project| !project.contains(['/', '\\'])),
                model: usage.model.as_deref().and_then(harness::model_name),
                computer: dimensions(&serde_json::json!({"host":usage.host})).computer,
                ..Dimensions::default()
            });
            *totals.entry((day, dim)).or_default() += tokens as f64;
        }
        for ((day, dim), total) in totals {
            self.tokens.add(dim, point(day, total));
            note(&mut self.tokens.through, day);
        }
    }

    /// Attach a safe coverage message to both charts fed by stored sessions.
    fn session_gap(&mut self, reason: &str) {
        self.tokens.explain(reason);
        self.duration.explain(reason);
    }
}

/// Use exact branch evidence whenever both sides have it, falling back to a unique item match.
fn writer_match<'a>(cohort: &'a Cohort, row: &Session) -> Option<(u64, &'a writers::Part, i64)> {
    let started = row
        .started
        .filter(|_| row.role.as_deref().is_some_and(harness::writer_role))?;
    let mut parts = cohort.parts.iter().filter(|(_, part)| {
        match row.branch.as_deref().zip(part.branch.as_deref()) {
            Some((observed, verified)) => {
                harness::branch_tag(verified).as_deref() == Some(observed)
            }
            None => row
                .item
                .as_ref()
                .is_some_and(|item| part.items.contains(item)),
        }
    });
    let (&pr, part) = parts.next()?;
    (parts.next().is_none() && (0..=part.at).contains(&started)).then_some((pr, part, started))
}

/// Consider a durable replacement only when its exact accepted-part measurement survives.
fn stored(db: &Connection, repo: &str, window: &RangeInclusive<i64>) -> Result<Vec<Value>, String> {
    let (charged, replaced) = super::super::repository_move::session_replacements(db, window)
        .map_err(super::super::database::database_error)?;
    query(
        db,
        &format!(
            "SELECT CASE WHEN typeof(s.session_id)='text' THEN s.session_id END AS session_id,
                CASE WHEN typeof(s.summary)='text' THEN s.summary END AS summary,
                CASE WHEN typeof(s.host)='text' THEN s.host END AS host,s.day,
                CASE WHEN typeof(s.tokens) IN ('text','integer') THEN s.tokens END AS tokens,
                ({charged}) AS charged,({replaced}) AS replaced
         FROM throughput_harness_session s WHERE s.repo COLLATE NOCASE=?1
         ORDER BY s.observed DESC,s.session_id"
        ),
        repo,
    )
}
