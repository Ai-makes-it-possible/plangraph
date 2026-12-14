//! Fills the route's benchmark cells: public index rows per leg and effort, and own pass rates.
//!
//! Stores every model and effort variant the Artificial Analysis models API lists in
//! `benchmark_source_models` (see [`source`]), and writes `catalog_benchmark_measurements` in the
//! catalog the route reads for each configured leg cell (origin `aa-index` for the public source,
//! `own` for finished runs). The catalog must already exist with the route's tables.
mod source;

use crate::route_shadow::input::{self, Attempt};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

const USAGE: &str = "usage: plangraph bench-fetch [--config FILE] [--source FILE] [--catalog DB] [--attempts FILE | --no-own] [--days N] | bench-fetch [--config FILE] --cells";
const DEFAULT_CONFIG: &str = "configuration/benchmark_legs.toml";
/// Own runs on one cell before the pass rate is stored; the planner ranks by it from this count
/// on (`OWN_P_HAT_MIN_RUNS`).
const OWN_MIN_RUNS: usize = 20;
const OWN_DAYS: u64 = 30;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    source_url: String,
    index_version: String,
    cell: Vec<CellSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CellSpec {
    model: String,
    harness: String,
    #[serde(default)]
    efforts: Vec<String>,
    /// Alias: the source slug when it is not the one derived from the model id.
    slug: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct Cell {
    model: String,
    effort: String,
    harness: String,
}

#[derive(Serialize)]
struct CellSlug<'a> {
    #[serde(flatten)]
    cell: &'a Cell,
    slug: &'a str,
}

#[derive(Serialize)]
struct Report<'a> {
    source: &'a str,
    source_models_stored: usize,
    rows_written: usize,
    cost_unknown: usize,
    own_rows_written: usize,
    own_below_floor: usize,
    unmatched: Vec<CellSlug<'a>>,
}

/// The catalog key the route looks a leg up by: a bare model is qualified with its harness.
fn qualify(model: &str, harness: &str) -> String {
    if model.contains('/') {
        model.into()
    } else {
        format!("{harness}/{model}")
    }
}

/// The source slug a model id names by itself: its last path segment, lowercase, dots as
/// dashes, with the effort appended when the id does not already end in it.
fn derived_slug(model: &str, effort: &str) -> String {
    let name = model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_lowercase()
        .replace('.', "-");
    if effort.is_empty() || name.ends_with(&format!("-{effort}")) {
        name
    } else {
        format!("{name}-{effort}")
    }
}

fn cells(config: &Config) -> Result<Vec<(Cell, String)>, String> {
    let mut out: Vec<(Cell, String)> = vec![];
    for spec in &config.cell {
        if spec.model.trim().is_empty() || spec.harness.trim().is_empty() {
            return Err("every cell needs a model and a harness".into());
        }
        let efforts = if spec.efforts.is_empty() {
            vec![String::new()]
        } else {
            spec.efforts.clone()
        };
        for effort in efforts {
            let cell = Cell {
                model: qualify(&spec.model.replace("{effort}", &effort), &spec.harness),
                effort: effort.clone(),
                harness: spec.harness.clone(),
            };
            if out.iter().any(|(known, _)| *known == cell) {
                return Err(format!(
                    "duplicate cell {} {} {}",
                    cell.model, cell.effort, cell.harness
                ));
            }
            let slug = spec.slug.as_ref().map_or_else(
                || derived_slug(&cell.model, &effort),
                |slug| slug.replace("{effort}", &effort),
            );
            out.push((cell, slug));
        }
    }
    Ok(out)
}

/// One source model: the index score, the cost per task when the source states it, and the
/// price and speed kept as provenance.
struct Measured {
    score: f64,
    cost: Option<f64>,
    record: Value,
}

fn finite(value: &Value, low: f64, high: f64) -> Option<f64> {
    value
        .as_f64()
        .filter(|v| v.is_finite() && *v >= low && *v <= high)
}

fn source_rows(data: &[Value]) -> BTreeMap<String, Measured> {
    let mut out = BTreeMap::new();
    for entry in data {
        let Some(slug) = entry["slug"].as_str() else {
            continue;
        };
        let Some(score) = finite(
            &entry["evaluations"]["artificial_analysis_intelligence_index"],
            0.0,
            100.0,
        ) else {
            continue;
        };
        let record = json!({
            "slug": slug,
            "price_1m_blended": finite(&entry["pricing"]["price_1m_blended_3_to_1"], 0.0, f64::MAX),
            "tok_per_s": finite(&entry["median_output_tokens_per_second"], 0.0, f64::MAX),
            "ttft_seconds": finite(&entry["median_time_to_first_token_seconds"], 0.0, f64::MAX),
        });
        out.entry(slug.to_owned()).or_insert(Measured {
            score,
            cost: finite(&entry["cost_per_task_usd"], 0.0, f64::MAX),
            record,
        });
    }
    out
}

fn fetch_source(
    config: &Config,
    home: &Path,
    env: &BTreeMap<String, String>,
) -> Result<Value, String> {
    let key = source::key(home, env)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into();
    agent
        .get(&config.source_url)
        .header("x-api-key", &key)
        .call()
        .map_err(|error| match error {
            ureq::Error::StatusCode(status) => format!("benchmark source returned HTTP {status}"),
            _ => "benchmark source request failed".into(),
        })?
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_json()
        .map_err(|_| "invalid benchmark source response".into())
}

fn open_catalog(path: &Path) -> Result<Connection, String> {
    let refuse = || {
        format!(
            "{}: not a route catalog; run catalog_db init-and-seed first",
            path.display()
        )
    };
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|_| refuse())?;
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table'
             AND name IN ('catalog_benchmarks', 'catalog_benchmark_measurements')",
            [],
            |row| row.get(0),
        )
        .map_err(|_| refuse())?;
    if tables != 2 {
        return Err(refuse());
    }
    Ok(conn)
}

struct Own {
    cell: Cell,
    n: usize,
    ok: usize,
    cost: Option<f64>,
}

/// Pass rate per cell over finished runs: an `ok` exit counts as a pass.
fn own_rates(rows: &[Attempt], since: DateTime<Utc>) -> Vec<Own> {
    let mut tally = BTreeMap::<Cell, (usize, usize, f64, usize)>::new();
    for row in rows.iter().filter(|row| row.started_at >= since) {
        let (Some(model), Some(harness)) = (row.requested_model.as_deref(), row.harness.as_deref())
        else {
            continue;
        };
        if row.exit_class.is_empty() || model.is_empty() || harness.is_empty() {
            continue;
        }
        let cell = Cell {
            model: qualify(model, harness),
            effort: row.effort.clone().unwrap_or_default(),
            harness: harness.into(),
        };
        let entry = tally.entry(cell).or_default();
        entry.0 += 1;
        entry.1 += usize::from(row.exit_class == "ok");
        if let Some(cost) = row.cost.filter(|c| c.is_finite() && *c >= 0.0) {
            entry.2 += cost;
            entry.3 += 1;
        }
    }
    tally
        .into_iter()
        .map(|(cell, (n, ok, cost, known))| Own {
            cell,
            n,
            ok,
            cost: (known > 0).then(|| cost / known as f64),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn upsert(
    conn: &Connection,
    cell: &Cell,
    origin: &str,
    score: f64,
    score_se: Option<f64>,
    n_runs: Option<usize>,
    cost: Option<f64>,
    index_version: Option<&str>,
    source_url: Option<&str>,
    record: &Value,
    now: DateTime<Utc>,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO catalog_benchmark_measurements
            (model_id, effort, harness, score, score_se, n_runs, cost_per_task_usd,
             index_version, source_url, source_date, source_record, measured_at, origin)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            cell.model,
            cell.effort,
            cell.harness,
            score,
            score_se,
            n_runs.map(|n| n as i64),
            cost,
            index_version,
            source_url,
            now.date_naive().to_string(),
            record.to_string(),
            now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            origin,
        ],
    )
    .map(drop)
}

struct Options {
    config: PathBuf,
    source: Option<PathBuf>,
    catalog: Option<PathBuf>,
    attempts: Option<PathBuf>,
    own: bool,
    days: u64,
    list_cells: bool,
}

fn options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        config: PathBuf::from(DEFAULT_CONFIG),
        source: None,
        catalog: None,
        attempts: None,
        own: true,
        list_cells: false,
        days: OWN_DAYS,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or(USAGE);
        match arg.as_str() {
            "--config" => options.config = value()?.into(),
            "--source" => options.source = Some(value()?.into()),
            "--catalog" => options.catalog = Some(value()?.into()),
            "--attempts" if options.own => options.attempts = Some(value()?.into()),
            "--no-own" if options.attempts.is_none() => options.own = false,
            "--cells" => options.list_cells = true,
            "--days" => {
                options.days = value()?
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("--days must be a positive integer")?
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok(options)
}

fn run(
    home: &Path,
    env: &BTreeMap<String, String>,
    options: &Options,
    out: &mut dyn Write,
) -> Result<bool, String> {
    let text = std::fs::read_to_string(&options.config)
        .map_err(|_| format!("cannot read {}", options.config.display()))?;
    let config: Config =
        toml::from_str(&text).map_err(|e| format!("{}: {e}", options.config.display()))?;
    let cells = cells(&config)?;
    if options.list_cells {
        let list: Vec<_> = cells
            .iter()
            .map(|(cell, slug)| CellSlug { cell, slug })
            .collect();
        serde_json::to_writer(&mut *out, &list).map_err(|e| e.to_string())?;
        writeln!(out).map_err(|e| e.to_string())?;
        return Ok(true);
    }
    let catalog = options
        .catalog
        .clone()
        .or_else(|| {
            env.get("PLANGRAPH_CATALOG_DB").map(|path| {
                path.strip_prefix("~/")
                    .map_or_else(|| PathBuf::from(path), |rest| home.join(rest))
            })
        })
        .unwrap_or_else(|| home.join(".cache/plangraph/spawner_catalog.db"));
    let mut conn = open_catalog(&catalog)?;
    let (document, source) = match &options.source {
        Some(file) => (
            serde_json::from_slice(
                &std::fs::read(file).map_err(|_| format!("cannot read {}", file.display()))?,
            )
            .map_err(|_| format!("{}: invalid JSON", file.display()))?,
            "file",
        ),
        None => (fetch_source(&config, home, env)?, "url"),
    };
    let data = document["data"]
        .as_array()
        .ok_or("benchmark source has no data array")?;
    let measured = source_rows(data);
    let now = Utc::now();
    let own = if options.own {
        let since = now - chrono::Duration::days(options.days as i64);
        let (rows, _) = input::attempts(env, options.attempts.as_deref(), since, now)?;
        own_rates(&rows, since)
    } else {
        vec![]
    };
    let source_url = (source == "url").then_some(config.source_url.as_str());
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let source_models_stored =
        source::store(&tx, data, now).map_err(|e| format!("cannot store source models: {e}"))?;
    let mut report = Report {
        source,
        source_models_stored,
        rows_written: 0,
        cost_unknown: 0,
        own_rows_written: 0,
        own_below_floor: 0,
        unmatched: vec![],
    };
    for (cell, slug) in &cells {
        let Some(row) = measured.get(slug) else {
            report.unmatched.push(CellSlug { cell, slug });
            continue;
        };
        upsert(
            &tx,
            cell,
            "aa-index",
            row.score,
            None,
            None,
            row.cost,
            Some(&config.index_version),
            source_url,
            &row.record,
            now,
        )
        .map_err(|e| format!("cannot write benchmark row: {e}"))?;
        report.rows_written += 1;
        report.cost_unknown += usize::from(row.cost.is_none());
    }
    for rate in &own {
        if rate.n < OWN_MIN_RUNS {
            report.own_below_floor += 1;
            continue;
        }
        let p = rate.ok as f64 / rate.n as f64;
        let se = 100.0 * (p * (1.0 - p) / rate.n as f64).sqrt();
        let record = json!({"window_days": options.days, "runs": rate.n, "ok": rate.ok});
        upsert(
            &tx,
            &rate.cell,
            "own",
            100.0 * p,
            Some(se),
            Some(rate.n),
            rate.cost,
            None,
            None,
            &record,
            now,
        )
        .map_err(|e| format!("cannot write own row: {e}"))?;
        report.own_rows_written += 1;
    }
    tx.commit().map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut *out, &report).map_err(|e| e.to_string())?;
    writeln!(out).map_err(|e| e.to_string())?;
    Ok(report.unmatched.is_empty())
}

/// `plangraph bench-fetch`: exit 0 when every cell was matched, 1 when the source lacks a
/// configured slug (matched rows are still stored), 2 on an error.
pub fn cli(args: &[String]) -> i32 {
    if args == ["--help"] || args == ["-h"] {
        println!("{USAGE}");
        return 0;
    }
    let result = (|| {
        let options = options(args)?;
        let home = std::env::home_dir().ok_or("home unavailable")?;
        let env = crate::env::load(&crate::env::default_path()?, std::env::vars())?;
        run(&home, &env, &options, &mut std::io::stdout().lock())
    })();
    match result {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => {
            eprintln!("bench-fetch: {error}");
            2
        }
    }
}
