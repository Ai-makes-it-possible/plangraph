//! The daily series and the batch tools' part ledger.
use chrono::NaiveDate;
use postgres::Client;
use serde_json::Value;

/// A metric: its name, the sources it rests on and a query yielding `(value, unknown)`.
struct Metric {
    name: &'static str,
    sources: &'static [&'static str],
    query: &'static str,
}

/// Recomputed whenever its day is asked for; `$1` is the repository, `$2` the day.
const EVENTS: [Metric; 6] = [
    Metric {
        name: "merged_prs",
        sources: &["pulls"],
        query: "SELECT count(*)::float8, 0::bigint FROM {schema}.pr
                WHERE repo = $1 AND (merged_at AT TIME ZONE 'UTC')::date = $2::text::date",
    },
    Metric {
        name: "pr_lead_seconds_median",
        sources: &["pulls"],
        query: "SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY v.lead_seconds),
                       count(*) FILTER (WHERE v.lead_seconds IS NULL)
                FROM {schema}.v_pr_lead_time v
                JOIN {schema}.pr p ON p.repo = v.repo AND p.number = v.number
                WHERE v.repo = $1
                  AND (COALESCE(v.landed_at, p.closed_at) AT TIME ZONE 'UTC')::date = $2::text::date",
    },
    Metric {
        name: "wait_after_green_seconds_median",
        sources: &["pulls", "runs"],
        query: "SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY wait_seconds),
                       count(*) FILTER (WHERE wait_seconds IS NULL)
                FROM {schema}.v_wait_after_green
                WHERE repo = $1 AND (merged_at AT TIME ZONE 'UTC')::date = $2::text::date",
    },
    Metric {
        name: "pr_heads_median",
        sources: &["pulls", "runs"],
        query: "SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY v.heads_observed::float8),
                       count(*) FILTER (WHERE v.heads_without_run > 0)
                FROM {schema}.v_fix_rounds v
                JOIN {schema}.pr p ON p.repo = v.repo AND p.number = v.number
                WHERE v.repo = $1 AND (p.merged_at AT TIME ZONE 'UTC')::date = $2::text::date",
    },
    Metric {
        name: "ci_job_hours",
        sources: &["runs"],
        query: "SELECT CASE WHEN count(*) = 0 THEN 0::float8 ELSE sum(job_hours) END,
                       COALESCE(sum(unknown), 0)::bigint
                FROM {schema}.v_ci_cost WHERE repo = $1 AND day = $2::text::date",
    },
    Metric {
        name: "red_main_updates",
        sources: &["refs", "runs"],
        query: "SELECT count(*) FILTER (WHERE red)::float8, count(*) FILTER (WHERE red IS NULL)
                FROM {schema}.v_red_main v
                WHERE v.repo = $1 AND (v.at AT TIME ZONE 'UTC')::date = $2::text::date",
    },
];

/// Observed once, on the day it is observed; only an unknown value is replaced.
const GAUGES: [Metric; 2] = [
    Metric {
        name: "open_prs",
        sources: &["pulls"],
        query: "SELECT count(*)::float8, 0::bigint FROM {schema}.pr
                WHERE repo = $1 AND state = 'open' AND $2::text <> ''",
    },
    Metric {
        name: "unfinished_attempts",
        sources: &["runs"],
        query: "SELECT count(*)::float8, 0::bigint FROM {schema}.ci_run
                WHERE repo = $1 AND status <> 'completed' AND $2::text <> ''",
    },
];

fn failed(error: postgres::Error) -> String {
    let code = error.code().map_or("no code", |code| code.code());
    format!("cannot write the daily series ({code})")
}

/// The value and its unknown count; an open gap or a source never read makes it unknown.
fn measure(
    tx: &mut postgres::Transaction,
    schema: &str,
    repo: &str,
    day: &str,
    metric: &Metric,
) -> Result<(Option<f64>, i64), String> {
    let mut unread = 0;
    for source in metric.sources {
        let row = tx
            .query_one(
                &format!(
                    "SELECT (SELECT count(*) FROM {schema}.ingest_gap
                             WHERE repo = $1 AND source = $2 AND closed_at IS NULL),
                            EXISTS (SELECT 1 FROM {schema}.ingest_cursor
                                    WHERE repo = $1 AND source = $2)"
                ),
                &[&repo, source],
            )
            .map_err(failed)?;
        unread += row.get::<_, i64>(0) + i64::from(!row.get::<_, bool>(1));
    }
    let query = metric.query.replace("{schema}", schema);
    let row = tx.query_one(&query, &[&repo, &day]).map_err(failed)?;
    let value: Option<f64> = row.get(0);
    let unknown: i64 = row.get(1);
    Ok((value.filter(|_| unread == 0), unknown + unread))
}

/// Recompute the events of `day` atomically and store the gauges observed `today`.
pub fn daily(
    client: &mut Client,
    schema: &str,
    repo: &str,
    day: NaiveDate,
    today: NaiveDate,
) -> Result<(), String> {
    let mut tx = client
        .build_transaction()
        .isolation_level(postgres::IsolationLevel::RepeatableRead)
        .start()
        .map_err(failed)?;
    let (day, today) = (day.to_string(), today.to_string());
    tx.execute(
        &format!(
            "DELETE FROM {schema}.baseline_daily
             WHERE repo = $1 AND day = $2::text::date AND kind = 'event'"
        ),
        &[&repo, &day],
    )
    .map_err(failed)?;
    for metric in &EVENTS {
        let (value, unknown) = measure(&mut tx, schema, repo, &day, metric)?;
        tx.execute(
            &format!(
                "INSERT INTO {schema}.baseline_daily (repo, day, metric, kind, value, unknown)
                 VALUES ($1, $2::text::date, $3, 'event', $4, $5)"
            ),
            &[&repo, &day, &metric.name, &value, &unknown],
        )
        .map_err(failed)?;
    }
    for metric in &GAUGES {
        let (value, unknown) = measure(&mut tx, schema, repo, &today, metric)?;
        tx.execute(
            &format!(
                "INSERT INTO {schema}.baseline_daily AS t (repo, day, metric, kind, value, unknown)
                 VALUES ($1, $2::text::date, $3, 'gauge', $4, $5)
                 ON CONFLICT (repo, day, metric) DO UPDATE
                 SET value = EXCLUDED.value, unknown = EXCLUDED.unknown, observed_at = now()
                 WHERE t.value IS NULL AND EXCLUDED.value IS NOT NULL"
            ),
            &[&repo, &today, &metric.name, &value, &unknown],
        )
        .map_err(failed)?;
    }
    tx.commit().map_err(failed)
}

/// The `(part pull request, head)` pairs of a train manifest.
pub fn manifest_parts(manifest: &str) -> Result<Vec<(i64, String)>, String> {
    let value: Value = serde_json::from_str(manifest).map_err(|_| "unreadable train manifest")?;
    let parts = value["parts"]
        .as_array()
        .filter(|parts| !parts.is_empty())
        .ok_or("the train manifest lists no parts")?;
    parts
        .iter()
        .map(|part| {
            let pr = part["pr"].as_i64().ok_or("a manifest part lacks its pr")?;
            let head = part["head"]
                .as_str()
                .ok_or("a manifest part lacks its head")?;
            Ok((pr, head.to_string()))
        })
        .collect()
}

/// Record the parts of one batch pull request; returns the rows that were new.
pub fn record_parts(
    client: &mut Client,
    schema: &str,
    repo: &str,
    batch_pr: i64,
    parts: &[(i64, String)],
) -> Result<u64, String> {
    let mut tx = client.transaction().map_err(failed)?;
    let mut rows = 0;
    for (pr, head) in parts {
        rows += tx
            .execute(
                &format!(
                    "INSERT INTO {schema}.batch_part (repo, batch_pr, part_pr, part_head)
                     VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING"
                ),
                &[&repo, &batch_pr, pr, head],
            )
            .map_err(failed)?;
    }
    tx.commit().map_err(failed)?;
    Ok(rows)
}
