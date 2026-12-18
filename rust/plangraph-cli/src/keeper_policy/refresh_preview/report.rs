//! Parse the daemon's terminal counters and group its authoritative close proposals.
use super::python::Result;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const STAGES: &[&str] = &[
    "candidate_snapshot",
    "decision_snapshot",
    "default_ref",
    "work_index",
    "delivery_lookup",
    "landing_warm",
    "open_lanes",
    "deploy_snapshot",
    "publish_wait",
    "merged_pr_for",
    "check_runs",
    "residual",
];

pub(super) struct Timing<'a> {
    pub(super) outcome: &'a str,
    elapsed_ms: u64,
    stages: BTreeMap<&'a str, u64>,
}

impl<'a> Timing<'a> {
    /// Decode the terminal Keeper timing line rather than measuring wrapper setup as refresh work.
    pub(super) fn parse(log: &'a str) -> Result<Self> {
        let record = log
            .lines()
            .rev()
            .find(|line| line.contains("merge_index_refresh") && line.contains(" outcome="))
            .ok_or("Keeper refresh produced no timing record")?;
        let facts: BTreeMap<_, _> = record
            .split_whitespace()
            .filter_map(|token| token.split_once('='))
            .collect();
        let number = |key: &str| {
            facts
                .get(key)
                .and_then(|value| value.parse::<u64>().ok())
                .ok_or_else(|| format!("Keeper timing omitted {key}"))
        };
        Ok(Self {
            outcome: facts
                .get("outcome")
                .ok_or("Keeper timing omitted its outcome")?,
            elapsed_ms: number("elapsed_ms")?,
            stages: STAGES
                .iter()
                .map(|&stage| Ok((stage, number(&format!("{stage}_ms"))?)))
                .collect::<Result<_>>()?,
        })
    }

    /// Print stage durations in the daemon's naming and its 180 second comparison.
    pub(super) fn print(&self) {
        println!(
            "merge_refresh outcome={} elapsed_seconds={:.3} budget_seconds=180 within_budget={}",
            self.outcome,
            self.elapsed_ms as f64 / 1000.,
            self.elapsed_ms < 180_000 && self.outcome != "budget_exceeded"
        );
        for stage in STAGES {
            println!(
                "stage {stage} seconds={:.3}",
                self.stages[stage] as f64 / 1000.
            );
        }
    }
}

#[derive(Default)]
pub(super) struct Proposals {
    groups: BTreeMap<(Option<u64>, String), BTreeSet<String>>,
    errors: BTreeMap<String, String>,
    after: Option<String>,
}

impl Proposals {
    /// Group authoritative preview results and verify that paging advances.
    pub(super) fn add<'a>(&mut self, report: &'a Value) -> Result<Option<&'a str>> {
        for (project, reason) in report["scan_errors"].as_object().into_iter().flatten() {
            self.errors.insert(
                project.clone(),
                reason.as_str().unwrap_or("unknown").to_owned(),
            );
        }
        for item in report["would_close"]
            .as_array()
            .ok_or("Keeper preview omitted would_close")?
        {
            let key = item["key"]
                .as_str()
                .ok_or("Keeper preview omitted an item key")?;
            for proof in item["prs"]
                .as_array()
                .ok_or("Keeper preview omitted landing proofs")?
            {
                let sha = proof["merge_sha"]
                    .as_str()
                    .ok_or("Keeper preview omitted a merge commit")?;
                self.groups
                    .entry((proof["pr"].as_u64(), sha.to_owned()))
                    .or_default()
                    .insert(key.to_owned());
            }
        }
        let next = report["next_after"].as_str();
        if let Some(next) = next {
            if next.is_empty() || self.after.as_deref().is_some_and(|after| after >= next) {
                return Err("Keeper preview paging did not advance".into());
            }
            self.after = Some(next.to_owned());
        } else if !report["next_after"].is_null() {
            return Err("Keeper preview returned an invalid page cursor".into());
        }
        Ok(next)
    }

    /// Print each proven landing and the items its merge would close.
    pub(super) fn print(&self) {
        for ((pr, sha), items) in &self.groups {
            let pr = pr.map_or_else(|| "none".into(), |number| number.to_string());
            println!(
                "would_close pr={pr} merge={sha} items={}",
                items.iter().cloned().collect::<Vec<_>>().join(",")
            );
        }
        for (project, error) in &self.errors {
            println!(
                "scan_error project={} reason={}",
                project.replace(char::is_whitespace, " "),
                error.replace(['\n', '\r', '\t'], " ")
            );
        }
        println!("would_close_prs={}", self.groups.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn refresh_report_uses_daemon_stages_and_groups_each_landing_across_pages() {
        let stages: Vec<_> = STAGES
            .iter()
            .map(|stage| format!("{stage}_ms=1234"))
            .collect();
        let log = format!(
            "keeper: merge_index_refresh outcome=ready elapsed_ms=30000 {}",
            stages.join(" ")
        );
        let metrics = Timing::parse(&log).unwrap();
        assert_eq!(metrics.stages["open_lanes"], 1234);
        assert_eq!(metrics.elapsed_ms, 30000);
        let mut report = Proposals::default();
        let page = json!({"would_close":[{"key":"demo:A","prs":[{"pr":27,"merge_sha":"first"}]}],"next_after":"demo:A"});
        assert_eq!(report.add(&page).unwrap(), Some("demo:A"));
        assert!(report.add(&page).is_err());
        let page = json!({"would_close":[{"key":"demo:B","prs":[{"pr":27,"merge_sha":"first"},{"pr":27,"merge_sha":"second"}]}],"next_after":null});
        assert_eq!(report.add(&page).unwrap(), None);
        assert_eq!(
            report.groups[&(Some(27), "first".into())],
            BTreeSet::from(["demo:A".into(), "demo:B".into()])
        );
        assert_eq!(
            report.groups[&(Some(27), "second".into())],
            BTreeSet::from(["demo:B".into()])
        );
    }
}
