//! Read operations of the GitHub REST API over the `gh` program, shared by ci-watch and the
//! telemetry ingestion. A caller supplies the runner, which owns its deadline; nothing here writes.
use std::collections::BTreeMap;
use std::process::Command;

use serde_json::Value;

/// Run `gh` with these arguments and return what it printed when it succeeded.
pub type Run<'a> = dyn FnMut(&[&str]) -> Result<String, String> + 'a;

/// The plain runner: one `gh` process, its error text suppressed.
pub fn gh(args: &[&str]) -> Result<String, String> {
    String::from_utf8(gh_bytes(args)?).map_err(|_| "non-UTF8 response".into())
}

/// The plain runner for a binary answer, such as an artifact archive.
pub fn gh_bytes(args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("gh")
        .args(args)
        .output()
        .map_err(|_| "cannot execute gh")?;
    if !output.status.success() {
        return Err("gh request failed (details suppressed)".into());
    }
    Ok(output.stdout)
}

/// The API path of an endpoint of one repository.
pub fn path(repo: &str, endpoint: &str) -> String {
    format!("repos/{repo}/{endpoint}")
}

/// The endpoint of one attempt of a workflow run.
pub fn attempt(run: u64, attempt: u64) -> String {
    format!("actions/runs/{run}/attempts/{attempt}")
}

/// The endpoint of the jobs of one attempt, a hundred a page.
pub fn attempt_jobs(run: u64, number: u64) -> String {
    format!("{}/jobs?per_page=100", attempt(run, number))
}

/// Every page of a listing, followed by `gh`.
pub fn pages(
    run: &mut Run,
    repo: &str,
    endpoint: &str,
    field: Option<&str>,
) -> Result<Vec<Value>, String> {
    parse_pages(&run(&["api", "--paginate", &path(repo, endpoint)])?, field)
}

/// The rows of one page.
pub fn page(
    run: &mut Run,
    repo: &str,
    endpoint: &str,
    field: Option<&str>,
) -> Result<Vec<Value>, String> {
    parse_pages(&run(&["api", &path(repo, endpoint)])?, field)
}

/// Every row of a listing that states `total_count`.
pub fn inventory(
    run: &mut Run,
    repo: &str,
    endpoint: &str,
    field: &str,
) -> Result<Vec<Value>, String> {
    parse_inventory(&run(&["api", "--paginate", &path(repo, endpoint)])?, field)
}

/// One object.
pub fn value(run: &mut Run, repo: &str, endpoint: &str) -> Result<Value, String> {
    let raw = run(&["api", &path(repo, endpoint)])?;
    serde_json::from_str(&raw).map_err(|_| "invalid gh JSON".into())
}

/// Decode every page, requiring a response even when the result set is empty.
pub fn parse_pages(raw: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
    // --paginate emits successive JSON values, including on older gh releases
    // that do not support --slurp.
    if raw.trim().is_empty() {
        return Err("missing gh response".into());
    }
    let pages = serde_json::Deserializer::from_str(raw).into_iter::<Value>();
    let mut result = Vec::new();
    for page in pages {
        let page = page.map_err(|_| "invalid gh JSON")?;
        let rows = field
            .map_or(&page, |f| &page[f])
            .as_array()
            .ok_or("missing gh rows")?;
        result.extend(rows.iter().cloned());
    }
    Ok(result)
}

/// The largest `total_count` the pages state.
pub fn stated_total(raw: &str) -> Result<u64, String> {
    let mut total = 0;
    for page in serde_json::Deserializer::from_str(raw).into_iter::<Value>() {
        let page = page.map_err(|_| "invalid gh JSON")?;
        total = total.max(page["total_count"].as_u64().ok_or("missing gh total")?);
    }
    Ok(total)
}

/// Decode every page of a listing that states its size: the distinct rows must reach the largest
/// stated total.
pub fn parse_inventory(raw: &str, field: &str) -> Result<Vec<Value>, String> {
    let mut rows = BTreeMap::new();
    for row in parse_pages(raw, Some(field))? {
        rows.insert(row["id"].as_u64().ok_or("unknown gh row")?, row);
    }
    if (rows.len() as u64) < stated_total(raw)? {
        return Err("incomplete gh listing".into());
    }
    Ok(rows.into_values().collect())
}
