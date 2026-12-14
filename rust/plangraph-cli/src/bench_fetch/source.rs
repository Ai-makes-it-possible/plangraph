//! The Artificial Analysis models store: every model and effort variant the source lists, with
//! every field it returns, whether or not a route leg maps to it.
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

pub(super) const KEY_ENV: &str = "ARTIFICIALANALYSIS_API_KEY";
pub(super) const KEY_FILE: &str = ".config/plangraph/artificialanalysis.key";
/// Effort suffixes the source appends to a model slug for a reasoning variant.
const EFFORTS: [&str; 7] = ["minimal", "low", "medium", "high", "xhigh", "max", "none"];

/// The API key: the environment variable, else the private key file in the home directory.
pub(super) fn key(home: &Path, env: &BTreeMap<String, String>) -> Result<String, String> {
    if let Some(key) = env.get(KEY_ENV).filter(|key| !key.trim().is_empty()) {
        return Ok(key.trim().to_owned());
    }
    let path = home.join(KEY_FILE);
    let missing =
        || format!("benchmark API key missing: create ~/{KEY_FILE} (mode 0600) or set {KEY_ENV}");
    let meta = std::fs::metadata(&path).map_err(|_| missing())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(format!("~/{KEY_FILE} must be mode 0600"));
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    let key = std::fs::read_to_string(&path).map_err(|_| missing())?;
    Some(key.trim().to_owned())
        .filter(|key| !key.is_empty())
        .ok_or_else(missing)
}

/// `(base slug, effort)` of a slug that ends in a known effort suffix, else `(slug, "")`.
pub(super) fn split_effort(slug: &str) -> (&str, &str) {
    EFFORTS
        .iter()
        .find_map(|effort| {
            slug.strip_suffix(effort)
                .and_then(|base| base.strip_suffix('-'))
                .filter(|base| !base.is_empty())
                .map(|base| (base, *effort))
        })
        .unwrap_or((slug, ""))
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|v| v.is_finite())
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty())
}

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS benchmark_source_models (
    slug TEXT PRIMARY KEY CHECK (length(trim(slug)) > 0),
    base_slug TEXT NOT NULL,
    effort TEXT NOT NULL,
    source_id TEXT,
    name TEXT,
    creator TEXT,
    creator_slug TEXT,
    release_date TEXT,
    intelligence_index REAL,
    coding_index REAL,
    math_index REAL,
    price_1m_input REAL,
    price_1m_output REAL,
    price_1m_blended REAL,
    price_1m_cache_read REAL,
    output_tok_per_s REAL,
    ttft_seconds REAL,
    first_answer_token_seconds REAL,
    evaluations TEXT NOT NULL,
    pricing TEXT NOT NULL,
    record TEXT NOT NULL,
    fetched_at TEXT NOT NULL
) STRICT";

/// Upsert every listed model; models no longer listed keep their last row. Returns the count.
pub(super) fn store(
    conn: &Connection,
    data: &[Value],
    now: DateTime<Utc>,
) -> rusqlite::Result<usize> {
    conn.execute_batch(SCHEMA)?;
    let fetched_at = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let mut stored = 0;
    for entry in data {
        let Some(slug) = text(&entry["slug"]) else {
            continue;
        };
        let (base, effort) = split_effort(slug);
        let evaluations = &entry["evaluations"];
        let pricing = &entry["pricing"];
        let creator = &entry["model_creator"];
        conn.execute(
            "INSERT OR REPLACE INTO benchmark_source_models VALUES
             (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
              ?19, ?20, ?21, ?22)",
            params![
                slug,
                base,
                effort,
                text(&entry["id"]),
                text(&entry["name"]),
                text(&creator["name"]),
                text(&creator["slug"]),
                text(&entry["release_date"]),
                number(&evaluations["artificial_analysis_intelligence_index"]),
                number(&evaluations["artificial_analysis_coding_index"]),
                number(&evaluations["artificial_analysis_math_index"]),
                number(&pricing["price_1m_input_tokens"]),
                number(&pricing["price_1m_output_tokens"]),
                number(&pricing["price_1m_blended_3_to_1"]),
                number(&pricing["price_1m_cache_read_tokens"])
                    .or_else(|| number(&pricing["price_1m_cached_input_tokens"])),
                number(&entry["median_output_tokens_per_second"]),
                number(&entry["median_time_to_first_token_seconds"]),
                number(&entry["median_time_to_first_answer_token"]),
                evaluations.to_string(),
                pricing.to_string(),
                entry.to_string(),
                fetched_at,
            ],
        )?;
        stored += 1;
    }
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use super::split_effort;

    #[test]
    fn effort_variants_split_from_their_base_slug() {
        assert_eq!(split_effort("gpt-6-2-sol-xhigh"), ("gpt-6-2-sol", "xhigh"));
        assert_eq!(
            split_effort("claude-opus-5-5-high"),
            ("claude-opus-5-5", "high")
        );
        assert_eq!(split_effort("mimo-v2-6-pro"), ("mimo-v2-6-pro", ""));
        assert_eq!(split_effort("high"), ("high", ""));
        assert_eq!(
            split_effort("deepseek-v4-1-flash-max"),
            ("deepseek-v4-1-flash", "max")
        );
    }
}
