//! Store collected facts. One transaction per source commits its rows, gaps and cursor together,
//! and a row that did not change is not written again.
use chrono::{DateTime, Duration, Utc};
use postgres::{Client, Transaction};

use super::{commits, pulls, refs, runs, since, stamp, Failure, Known, Source};

mod stores;
use stores::{store_commits, store_pulls, store_refs, store_runs};

/// How far back a source without a cursor starts.
const LOOKBACK_DAYS: i64 = 14;

/// What one run of the ingestion stored and could not read.
#[derive(Debug, Default, PartialEq)]
pub struct Summary {
    pub rows: u64,
    pub gaps: Vec<String>,
}

fn failed(what: &str) -> impl Fn(postgres::Error) -> String + '_ {
    move |error| {
        let code = error.code().map_or("no code", |code| code.code());
        format!("cannot {what} ({code})")
    }
}

struct Writer<'a> {
    tx: Transaction<'a>,
    schema: &'a str,
    repo: &'a str,
    rows: u64,
}

impl<'a> Writer<'a> {
    /// Open the transaction of one source; writers of one repository and source take turns.
    fn begin(
        client: &'a mut Client,
        schema: &'a str,
        repo: &'a str,
        source: &str,
    ) -> Result<Writer<'a>, String> {
        let mut tx = client.transaction().map_err(failed("begin a write"))?;
        let lock = format!("{schema}/{repo}/{source}");
        tx.execute("SELECT pg_advisory_xact_lock(hashtext($1))", &[&lock])
            .map_err(failed("lock the source"))?;
        Ok(Writer {
            tx,
            schema,
            repo,
            rows: 0,
        })
    }

    fn write(
        &mut self,
        statement: &str,
        values: &[&(dyn postgres::types::ToSql + Sync)],
    ) -> Result<(), String> {
        self.rows += self
            .tx
            .execute(statement, values)
            .map_err(failed("store a row"))?;
        Ok(())
    }

    /// Gaps for what failed; with nothing failed, the source's open gaps close and its cursor moves.
    fn finish(
        mut self,
        source: &str,
        watermark: Option<&str>,
        failures: &[Failure],
        summary: &mut Summary,
    ) -> Result<(), String> {
        let (schema, repo) = (self.schema, self.repo);
        for failure in failures {
            self.write(
                &format!(
                    "INSERT INTO {schema}.ingest_gap (repo, source, scope, reason)
                     VALUES ($1, $2, $3, $4)
                     ON CONFLICT (repo, source, scope) WHERE closed_at IS NULL DO NOTHING"
                ),
                &[&repo, &source, &failure.scope, &failure.reason],
            )?;
            summary.gaps.push(format!("{source} {}", failure.scope));
        }
        if failures.is_empty() {
            self.write(
                &format!(
                    "UPDATE {schema}.ingest_gap SET closed_at = now()
                     WHERE repo = $1 AND source = $2 AND closed_at IS NULL"
                ),
                &[&repo, &source],
            )?;
            if let Some(mark) = watermark {
                self.write(
                    &format!(
                        "INSERT INTO {schema}.ingest_cursor AS t (repo, source, watermark)
                         VALUES ($1, $2, $3)
                         ON CONFLICT (repo, source) DO UPDATE SET watermark = EXCLUDED.watermark
                         WHERE t.watermark < EXCLUDED.watermark"
                    ),
                    &[&repo, &source, &mark],
                )?;
            }
        }
        summary.rows += self.rows;
        self.tx.commit().map_err(failed("commit a source"))
    }
}

fn cursor(
    client: &mut Client,
    schema: &str,
    repo: &str,
    source: &str,
) -> Result<Option<String>, String> {
    let row = client
        .query_opt(
            &format!("SELECT watermark FROM {schema}.ingest_cursor WHERE repo=$1 AND source=$2"),
            &[&repo, &source],
        )
        .map_err(failed("read a cursor"))?;
    Ok(row.map(|row| row.get(0)))
}

/// Attempts stored as completed since the stamp, and those still open or pending.
fn known(client: &mut Client, schema: &str, repo: &str, from: &str) -> Result<Known, String> {
    let mut known = Known::default();
    let rows = client
        .query(
            &format!(
                "SELECT run_id, attempt, status = 'completed' FROM {schema}.ci_run
                 WHERE repo = $1 AND (status <> 'completed' OR created_at >= $2::text::timestamptz)"
            ),
            &[&repo, &from],
        )
        .map_err(failed("read stored attempts"))?;
    for row in rows {
        let attempt = (row.get(0), row.get(1));
        if row.get(2) {
            known.done.insert(attempt);
        } else {
            known.open.insert(attempt);
        }
    }
    let pending = client
        .query(
            &format!("SELECT key FROM {schema}.ingest_pending WHERE repo=$1 AND source='runs'"),
            &[&repo],
        )
        .map_err(failed("read pending attempts"))?;
    for row in pending {
        let key: String = row.get(0);
        if let Some((run, attempt)) = key.split_once('/') {
            if let (Ok(run), Ok(attempt)) = (run.parse(), attempt.parse()) {
                known.open.insert((run, attempt));
            }
        }
    }
    Ok(known)
}

/// Discover and refresh every source of one repository. `from` overrides the cursors for a backfill.
pub fn ingest(
    source: &mut dyn Source,
    client: &mut Client,
    schema: &str,
    repo: &str,
    now: DateTime<Utc>,
    from: Option<&str>,
) -> Result<Summary, String> {
    let mut summary = Summary::default();
    // Overlap: how far behind its cursor each source is read again.
    let starts = [
        ("pulls", Duration::hours(1)),
        ("runs", Duration::days(7)),
        ("refs", Duration::days(1)),
        ("commits", Duration::days(1)),
    ];
    for (name, overlap) in starts {
        let mark = cursor(client, schema, repo, name)?;
        let start = match from {
            Some(from) => from.to_string(),
            None => since(mark.as_deref(), now, overlap, Duration::days(LOOKBACK_DAYS)),
        };
        match name {
            "pulls" => {
                let scope = pulls(source, &start);
                let writer = Writer::begin(client, schema, repo, name)?;
                store_pulls(writer, &scope, &mut summary)?;
            }
            "runs" => {
                let known = known(client, schema, repo, &start)?;
                let scope = runs(source, &start, &stamp(now), &known);
                let writer = Writer::begin(client, schema, repo, name)?;
                store_runs(writer, &scope, &mut summary)?;
            }
            "refs" => {
                let scope = refs(source, &start);
                let writer = Writer::begin(client, schema, repo, name)?;
                store_refs(writer, &scope, &mut summary)?;
            }
            _ => {
                let scope = commits(source, &start);
                let writer = Writer::begin(client, schema, repo, name)?;
                store_commits(writer, &scope, &mut summary)?;
            }
        }
    }
    Ok(summary)
}
