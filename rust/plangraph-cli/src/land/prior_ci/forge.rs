//! Complete, counted reads of the forge's Tests run and job lists.

use crate::ci_watch::github::Github;
use serde_json::Value;
use std::collections::BTreeSet;

/// Read every row of a paged list, checking the forge's reported count and unique IDs.
fn counted(
    gh: &mut impl Github,
    endpoint: &str,
    field: &str,
    noun: &str,
) -> Result<Vec<Value>, String> {
    let mut rows = Vec::new();
    let mut ids = BTreeSet::new();
    let mut expected = None;
    for page in 1..=100 {
        let value = gh.value(&format!("{endpoint}&page={page}"))?;
        let count = value["total_count"]
            .as_u64()
            .ok_or_else(|| format!("missing {noun} count"))?;
        if *expected.get_or_insert(count) != count {
            return Err(format!("inconsistent {noun} count"));
        }
        let batch = value[field]
            .as_array()
            .ok_or_else(|| format!("missing {noun} rows"))?;
        for row in batch {
            let id = row["id"]
                .as_u64()
                .filter(|id| *id > 0)
                .ok_or_else(|| format!("missing {noun} ID"))?;
            if !ids.insert(id) {
                return Err(format!("duplicate {noun} ID"));
            }
        }
        rows.extend(batch.iter().cloned());
        if rows.len() as u64 == count {
            return Ok(rows);
        }
        if rows.len() as u64 > count || batch.len() < 100 {
            break;
        }
    }
    Err(format!("incomplete {noun} rows"))
}

/// Read every job in an exact attempt.
pub(in crate::land) fn attempt_jobs(
    gh: &mut impl Github,
    run: u64,
    attempt: u64,
) -> Result<Vec<Value>, String> {
    let rows = counted(
        gh,
        &format!("actions/runs/{run}/attempts/{attempt}/jobs?per_page=100"),
        "jobs",
        "attempt job",
    )?;
    if rows
        .iter()
        .any(|row| row["run_id"] != run || row["run_attempt"] != attempt)
    {
        return Err("attempt job identity mismatch".into());
    }
    Ok(rows)
}

/// Read the whole Tests history of one branch, newest first.
pub(super) fn tests_runs(gh: &mut impl Github, branch: &str) -> Result<Vec<Value>, String> {
    counted(
        gh,
        &format!(
            "actions/workflows/tests.yml/runs?branch={}&per_page=100",
            query(branch)
        ),
        "workflow_runs",
        "Tests run",
    )
}

/// Encode branch names as one API query value.
pub(in crate::land) fn query(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// A short, padded or repeating run list blocks instead of hiding a red.
#[cfg(test)]
#[test]
fn tests_run_history_must_be_complete_and_unique() {
    use serde_json::json;
    struct Forge(Vec<Value>);
    impl Github for Forge {
        fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!()
        }
        fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!()
        }
        fn value(&mut self, endpoint: &str) -> Result<Value, String> {
            let page: usize = endpoint.rsplit('=').next().unwrap().parse().unwrap();
            Ok(self.0[page - 1].clone())
        }
        fn log(&mut self, _: u64) -> Result<String, String> {
            unreachable!()
        }
        fn rerun(&mut self, _: u64) -> Result<(), String> {
            unreachable!()
        }
    }
    let list = |total: usize, rows: &[Value]| json!({"total_count": total, "workflow_runs": rows});
    let full: Vec<_> = (101..=200).map(|id| json!({ "id": id })).collect();
    let one = [json!({"id": 101})];
    for (pages, expected) in [
        (vec![list(2, &one)], "incomplete Tests run rows"),
        (vec![list(0, &one)], "incomplete Tests run rows"),
        (
            vec![list(101, &full), list(101, &one)],
            "duplicate Tests run ID",
        ),
        (
            vec![list(101, &full), list(102, &one)],
            "inconsistent Tests run count",
        ),
        (
            vec![json!({"workflow_runs": []})],
            "missing Tests run count",
        ),
    ] {
        assert_eq!(tests_runs(&mut Forge(pages), "topic"), Err(expected.into()));
    }
}
