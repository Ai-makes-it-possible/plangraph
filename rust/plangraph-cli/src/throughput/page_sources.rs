//! Which source each ledger chart is fed by, and why it lacks data.
use super::*;
use crate::throughput::sources;

/// Explain an empty hourly store or a repository with no readings, regardless of the chart span.
pub(super) fn hourly_empty_reason(db: &Connection, repo: &str) -> Option<&'static str> {
    if !table_exists(db, "throughput_hourly").ok()? {
        return Some(COLLECTOR_INACTIVE);
    }
    let (has_repo, has_readings): (bool, bool) = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM throughput_hourly WHERE repo=?1),
                    EXISTS(SELECT 1 FROM throughput_hourly)",
            [repo],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok()?;
    match (has_repo, has_readings) {
        (true, _) => None,
        (false, true) => Some("The store has no readings for this repository."),
        (false, false) => Some(COLLECTOR_INACTIVE),
    }
}

impl Charts {
    /// Name a source that stops every chart of the landing database.
    pub(super) fn name_source(&mut self, reason: &str) {
        for chart in self.all() {
            chart.reason = Some(reason.to_owned());
        }
    }

    /// Every chart this module fills.
    pub(super) fn all(&mut self) -> [&mut Chart; 7] {
        [
            &mut self.merged,
            &mut self.merge_time,
            &mut self.items,
            &mut self.duration,
            &mut self.rounds,
            &mut self.ci,
            &mut self.tokens,
        ]
    }

    /// Put the collector's stored source states beside the charts they feed, before anything a
    /// chart already says about its rows.
    pub(super) fn read_sources(&mut self, db: &Connection, repo: &str, now: i64) {
        let records = ("writer_records", "Writer records");
        let forge = ("forge_lookup", "Pull request lookup");
        let sources = [
            (&mut self.merged, forge),
            (&mut self.merge_time, forge),
            (&mut self.items, ("keeper_snapshot", "Keeper snapshot")),
            (&mut self.duration, records),
            (&mut self.rounds, records),
            (&mut self.ci, ("weekly_ci", "Weekly CI measurement")),
            (&mut self.tokens, records),
        ];
        for (chart, (name, label)) in sources {
            if let Some(reason) = sources::reason(db, repo, name, label, now) {
                chart.reason = Some(match chart.reason.take() {
                    Some(rows) => format!("{reason} {rows}"),
                    None => reason,
                });
            }
        }
        let session_reason = sources::reason(
            db,
            repo,
            crate::throughput::run_sessions::SOURCE,
            "Harness sessions",
            now,
        );
        if let Some(reason) = &session_reason {
            self.session_gap(reason);
        }
        match db.query_row(
            "SELECT unknown,skipped FROM throughput_harness_coverage WHERE repo=?1",
            [repo],
            |row| Ok((row.get::<_, Option<u64>>(0)?, row.get::<_, Option<u64>>(1)?)),
        ) {
            Ok((unknown, skipped)) => {
                if let Some(count) = unknown.filter(|count| *count > 0) {
                    self.session_gap(&format!(
                        "Harness sessions omitted with repository not known: {count}."
                    ));
                }
                if let Some(count) = skipped.filter(|count| *count > 0) {
                    self.session_gap(&format!(
                        "Oversized harness transcript lines skipped: {count}."
                    ));
                }
            }
            Err(_) if session_reason.is_none() => {
                self.session_gap("Harness sessions: no collector reading yet.")
            }
            Err(_) => {}
        }
    }
}
