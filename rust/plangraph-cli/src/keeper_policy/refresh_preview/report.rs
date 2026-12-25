//! Parse the daemon's terminal counters and group its authoritative close proposals.
use super::python::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const SPEC_ONLY_LANDING: &str = "spec_only_landing";
pub(super) const NET_DIFF_WITHOUT_ITEM: &str = "landing_net_diff_without_item_change";

/// Attach the same PR and refusal rows to the daemon's read-only response.
pub(super) fn attach_dispositions(session: &super::Session<'_>, report: &mut Value) -> Result<()> {
    let mut proposals = Proposals::default();
    proposals.add(report)?;
    let landings = session.indexed_landings(&proposals)?;
    report["dispositions"] = json!(proposals.rows(&landings));
    Ok(())
}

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
            self.elapsed_ms < 180_000 && self.outcome == "ready"
        );
        for stage in STAGES {
            println!(
                "stage {stage} seconds={:.3}",
                self.stages[stage] as f64 / 1000.
            );
        }
    }

    /// Include the scoped read and prefetch performed before the builder receives its snapshot.
    pub(super) fn account_for_scope(&mut self, candidate_ms: u64, fetch_ms: u64) {
        *self.stages.entry("candidate_snapshot").or_default() += candidate_ms;
        *self.stages.entry("default_ref").or_default() += fetch_ms;
        let residual = self.stages.entry("residual").or_default();
        *residual = residual.saturating_sub(candidate_ms + fetch_ms);
    }
}

#[derive(Default)]
pub(super) struct Proposals {
    groups: BTreeMap<(Option<u64>, String), BTreeSet<String>>,
    dispositions: Vec<Value>,
    errors: BTreeMap<String, String>,
    after: Option<String>,
}

impl Proposals {
    /// Group authoritative preview results and verify that paging advances.
    pub(super) fn add<'a>(&mut self, report: &'a Value) -> Result<Option<&'a str>> {
        let next = report["next_after"].as_str();
        if let Some(next) = next {
            if next.is_empty() || self.after.as_deref().is_some_and(|after| after >= next) {
                return Err("Keeper preview paging did not advance".into());
            }
            self.after = Some(next.to_owned());
        } else if !report["next_after"].is_null() {
            return Err("Keeper preview returned an invalid page cursor".into());
        }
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
                self.dispositions.push(json!({
                    "key": key, "project": null, "pr": proof["pr"],
                    "merge_sha": sha, "disposition": "would_close", "gate": null,
                    "landing_flags": item["landing_flags"], "seats_missing": item["flags"]["seats_missing"]
                }));
            }
        }
        for item in entries(report, "listed") {
            let reason = item["reason"]
                .as_str()
                .ok_or("Keeper omitted a refusal reason")?;
            self.dispositions.push(json!({
                "key": item["key"], "state": item["state"], "project": null, "pr": null,
                "merge_sha": null, "disposition": "listed", "gate": refusal_gate(reason),
                "reason": pg_worker_core::redact::redact(reason)
            }));
        }
        for item in entries(report, "deployment_pending") {
            for reason in entries(item, "missing").filter_map(Value::as_str) {
                let (disposition, gate) =
                    if crate::merge_close::deploy_scan::held_pair(item, reason) {
                        ("owner_hold", "owner_hold")
                    } else {
                        ("deployment_pending", deployment_gate(reason))
                    };
                self.dispositions.push(json!({
                    "key": item["key"], "project": null, "pr": null, "merge_sha": null,
                    "disposition": disposition, "gate": gate,
                    "reason": pg_worker_core::redact::redact(reason), "merged_at": item["merged_at"]
                }));
            }
        }
        for item in entries(report, "parts") {
            self.dispositions.push(json!({
                "key": item["key"], "project": item["project"], "pr": item["pr"],
                "merge_sha": item["merge_sha"], "disposition": "parts", "gate": "partial_delivery"
            }));
        }
        Ok(next)
    }

    pub(super) fn refusal_keys(&self) -> BTreeSet<&str> {
        self.dispositions
            .iter()
            .filter(|row| row["project"].is_null())
            .filter_map(|row| row["key"].as_str())
            .collect()
    }

    /// Annotate refused rows using the same pinned index the policy evaluated.
    /// A refusal can have multiple candidate repositories, so report all associations.
    fn with_landings(row: &Value, landings: Option<&BTreeSet<IndexedLanding>>) -> Vec<Value> {
        let Some(landings) = landings.filter(|_| row["project"].is_null()) else {
            return vec![row.clone()];
        };
        let matches: Vec<_> = landings
            .iter()
            .filter(|landing| {
                row["merge_sha"]
                    .as_str()
                    .is_none_or(|sha| landing.sha == sha)
            })
            .map(|landing| {
                let mut row = row.clone();
                row["project"] = json!(landing.project);
                if row["pr"].is_null() {
                    row["pr"] = json!(landing.pr);
                }
                row["merge_sha"] = json!(landing.sha);
                row["association"] = json!("pinned_index");
                row
            })
            .collect();
        if matches.is_empty() {
            vec![row.clone()]
        } else {
            matches
        }
    }

    /// Print both the policy dispositions and the summary of proposed closes.
    pub(super) fn print(&self, landings: &BTreeMap<String, BTreeSet<IndexedLanding>>) {
        for ((pr, sha), items) in &self.groups {
            let pr = pr.map_or_else(|| "none".into(), |number| number.to_string());
            println!(
                "would_close pr={pr} merge={sha} items={}",
                items.iter().cloned().collect::<Vec<_>>().join(",")
            );
        }
        for row in self.rows(landings) {
            println!("disposition {row}");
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

    /// Retain named refusals even when the pinned index cannot associate them with a PR.
    fn rows(&self, landings: &BTreeMap<String, BTreeSet<IndexedLanding>>) -> Vec<Value> {
        self.dispositions
            .iter()
            .flat_map(|row| {
                let matches = row["key"].as_str().and_then(|key| landings.get(key));
                Self::with_landings(row, matches)
            })
            .collect()
    }
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct IndexedLanding {
    pub(super) project: String,
    pub(super) pr: Option<u64>,
    pub(super) sha: String,
}

fn entries<'a>(value: &'a Value, field: &str) -> impl Iterator<Item = &'a Value> {
    value[field].as_array().into_iter().flatten()
}

fn deployment_gate(reason: &str) -> &'static str {
    match reason {
        "live_evidence_missing" | "no_deploy_reason_empty" => "live_evidence",
        _ => "deployment_pending",
    }
}

/// Give each named Keeper refusal its stable report class.
fn refusal_gate(reason: &str) -> &'static str {
    let (code, detail) = reason.split_once(": ").unwrap_or((reason, ""));
    let detail = detail.split_once(':').map_or(detail, |(name, _)| name);
    match (code, detail) {
        ("locked", _) => "lock",
        ("coverage" | "same_family" | "family_unknown", _) => "seats",
        (_, detail)
            if detail.starts_with("operator_seat_waiver_")
                || detail.starts_with("claude_seat_")
                || detail.starts_with("NO-WITNESS ") =>
        {
            "seats"
        }
        (_, "unmerged_work_or_lanes_unknown") => "lane_open_or_unknown",
        (_, "merged_pr_missing" | "merged_pr_proof_unavailable" | "merged_on_default_missing") => {
            "proof_missing"
        }
        (_, SPEC_ONLY_LANDING) => SPEC_ONLY_LANDING,
        (_, NET_DIFF_WITHOUT_ITEM) => NET_DIFF_WITHOUT_ITEM,
        (_, "deploy_pending") => "deployment_pending",
        (_, "owner_hold") => "owner_hold",
        (_, "live_evidence_missing" | "no_deploy_reason_empty") => "live_evidence",
        (
            _,
            "deploy_scan_not_warm" | "deploy_scan_unreadable" | "merge_repo_revision_unverified",
        ) => "deploy_snapshot",
        _ => "listed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A mixed row contributes separate hold and deploy dispositions.
    #[test]
    fn report_classifies_each_missing_pair_on_a_mixed_row() {
        let report = json!({
            "would_close": [],
            "listed": [{"key":"demo:A", "reason":"evidence_unverified: owner_hold: fixture"}],
            "deployment_pending": [{
                "key":"demo:B",
                "missing":["fixture:pg-feeder.timer","remote:pg-snapshot-pull.timer","live_evidence_missing"],
                "owner_holds":["fixture:pg-feeder.timer"]
            }]
        });
        let mut proposals = Proposals::default();
        proposals.add(&report).unwrap();
        assert_eq!(proposals.dispositions[0]["gate"], "owner_hold");
        for (row, disposition, gate) in [
            (1, "owner_hold", "owner_hold"),
            (2, "deployment_pending", "deployment_pending"),
            (3, "deployment_pending", "live_evidence"),
        ] {
            assert_eq!(proposals.dispositions[row]["disposition"], disposition);
            assert_eq!(proposals.dispositions[row]["gate"], gate);
        }
    }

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

    /// A spec-only landing keeps its refusal class in the structured preview.
    #[test]
    fn refresh_report_keeps_refusals_deployment_gates_and_partial_deliveries() {
        let mut report = Proposals::default();
        report.add(&json!({
            "would_close": [],
            "listed": [
                {"key":"demo:A","state":"open","reason":"evidence_unverified: unmerged_work_or_lanes_unknown"},
                {"key":"demo:B","state":"claimed","reason":"evidence_unverified: deploy_pending: live_evidence_missing, node:unit"},
                {"key":"demo:C","state":"in_review","reason":"locked: item is DONE"},
                {"key":"demo:D","state":"open","reason":"evidence_unverified: merged_pr_missing"},
                {"key":"demo:E","state":"open","reason":"coverage: review seat evidence missing"},
                {"key":"demo:G","state":"open","reason":"evidence_unverified: spec_only_landing"}
            ],
            "deployment_pending": [{"key":"demo:B","missing":["live_evidence_missing","node:unit"]}],
            "parts": [{"key":"demo:F","project":"demo","pr":27,"merge_sha":"part"}],
            "next_after":null
        })).unwrap();
        let observed: BTreeSet<_> = report
            .dispositions
            .iter()
            .filter_map(|row| row["gate"].as_str())
            .collect();
        assert_eq!(
            observed,
            BTreeSet::from([
                "lane_open_or_unknown",
                "deployment_pending",
                "live_evidence",
                "lock",
                "proof_missing",
                "seats",
                "partial_delivery",
                "spec_only_landing",
            ])
        );
        assert!(report
            .dispositions
            .iter()
            .any(|row| row["key"] == "demo:F" && row["pr"] == 27));
    }

    #[test]
    fn would_close_keeps_the_verified_pr_and_nested_seat_flag() {
        let mut report = Proposals::default();
        report
            .add(&json!({"would_close":[{"key":"demo:A",
                "prs":[{"pr":9,"merge_sha":"actual"}],
                "flags":{"seats_missing":{"reason":"NO-WITNESS"}}
            }]}))
            .unwrap();
        let candidates = BTreeSet::from([
            IndexedLanding {
                project: "actual-repo".into(),
                pr: Some(4),
                sha: "actual".into(),
            },
            IndexedLanding {
                project: "other-repo".into(),
                pr: Some(9),
                sha: "other".into(),
            },
        ]);
        let rows = Proposals::with_landings(&report.dispositions[0], Some(&candidates));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["project"], "actual-repo");
        assert_eq!(rows[0]["pr"], 9);
        assert_eq!(rows[0]["seats_missing"]["reason"], "NO-WITNESS");
    }
}
