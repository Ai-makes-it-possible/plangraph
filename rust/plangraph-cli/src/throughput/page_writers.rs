//! Associate reviewed heads and writer start times with the verified landing cohort.
use super::*;

#[derive(Default)]
pub(super) struct Cohort {
    pub heads: BTreeMap<String, i64>,
    pub parts: BTreeMap<u64, Part>,
}

pub(super) struct Part {
    pub at: i64,
    pub head: String,
    pub items: BTreeSet<String>,
    pub branch: Option<String>,
}

impl Cohort {
    /// Preserve the PR and its landed membership for review and session attribution.
    pub(super) fn add(&mut self, pr: u64, at: i64, head: &str, part: &Value) {
        self.heads.entry(head.to_owned()).or_insert(at);
        self.parts.entry(pr).or_insert_with(|| Part {
            at,
            head: head.into(),
            branch: part["source_receipt"]["head_branch"]
                .as_str()
                .map(str::to_owned),
            items: part["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        });
    }
}

impl Charts {
    /// Match existing writer starts and read per-PR witnessed heads from the finished review history.
    pub(super) fn writers<'a>(
        &mut self,
        cohort: &Cohort,
        records: impl Iterator<Item = &'a Value>,
        dimensions: impl Fn(&Value) -> Dimensions,
    ) {
        let mut matched = BTreeMap::new();
        let records: Vec<_> = records
            .filter(|record| !pg_worker_core::run::review_signal::is_origin_copy(record))
            .collect();
        for record in &records {
            if record["run_kind"] != "native-codex"
                || !record["role"]
                    .as_str()
                    .is_none_or(pg_worker_core::resource_history::harness::writer_role)
            {
                continue;
            }
            let Some(head) = record["final_head"]
                .as_str()
                .filter(|head| cohort.heads.contains_key(*head))
            else {
                continue;
            };
            if record["review"]["verdict"] == "ACCEPT" && record["review"]["head"] == head {
                matched
                    .entry(head)
                    .and_modify(|row| *row = None)
                    .or_insert(Some(*record));
            }
        }
        for (head, record) in &matched {
            let Some(record) = record else {
                continue;
            };
            let at = cohort.heads[*head];
            if let Some(seconds) = runs::seconds(&record["started"])
                .and_then(|start| at.checked_sub(start))
                .filter(|n| *n >= 0)
            {
                self.duration
                    .add(dimensions(record), point(at, seconds as f64));
                note(&mut self.duration.through, at);
            }
        }
        let mut missing = Vec::new();
        let mut partial = Vec::new();
        for (&pr, part) in &cohort.parts {
            let seat = records
                .iter()
                .any(|row| crate::land_queue::votes::decided_head(row) == Some(part.head.as_str()));
            let anchor = matched.get(part.head.as_str()).copied().flatten();
            if anchor.is_none() {
                partial.push(pr);
            }
            let history = anchor.into_iter().flat_map(|anchor| {
                std::iter::once(anchor).chain(records.iter().copied().filter(move |row| {
                    !std::ptr::eq(*row, anchor)
                        && row["run_kind"] == "native-codex"
                        && runs::round_pr(anchor).is_none_or(|number| number == pr)
                        && runs::round_pr(row) == Some(pr)
                        && anchor["batch_key"].is_string()
                        && row["batch_key"] == anchor["batch_key"]
                }))
            });
            let mut witnesses = history
                .flat_map(|row| row["reviews"].as_array().into_iter().flatten())
                .filter(|row| matches!(row["verdict"].as_str(), Some("ACCEPT" | "REQUEST_CHANGES")))
                .filter_map(|row| row["head"].as_str().filter(|head| !head.is_empty()))
                .collect::<BTreeSet<_>>();
            if seat {
                witnesses.insert(&part.head);
            }
            if witnesses.is_empty() {
                missing.push(pr);
            } else {
                self.rounds.add(
                    anchor.map_or_else(Dimensions::default, &dimensions),
                    point(part.at, witnesses.len() as f64),
                );
                note(&mut self.rounds.through, part.at);
            }
        }
        self.review_gaps(missing);
        if !partial.is_empty() {
            self.rounds.explain(&format!(
                "Partial review history for pull requests {}. Writer computer and model: not recorded.",
                pr_list(&partial)
            ));
        }
    }

    /// Name unmeasured pull requests even when other pull requests have witnessed reviews.
    pub(super) fn review_gaps(&mut self, gaps: impl IntoIterator<Item = u64>) {
        let gaps: Vec<_> = gaps.into_iter().collect();
        if gaps.is_empty() {
            return;
        }
        self.rounds.explain(&format!(
            "No reviewed heads were available for pull requests {}.",
            pr_list(&gaps)
        ));
    }
}

/// Format the affected pull requests for a chart explanation.
fn pr_list(prs: &[u64]) -> String {
    prs.iter()
        .map(|pr| format!("#{pr}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Repeated verdicts on a head are one round, and a PR without evidence is named.
    #[test]
    fn telemetry_review_rounds_count_distinct_heads_and_name_missing_prs() {
        let mut cohort = Cohort::default();
        cohort.add(31, 100, "three", &Value::Null);
        cohort.add(32, 101, "missing", &Value::Null);
        cohort.add(33, 102, "seat-only", &Value::Null);
        let rows = [
            json!({"run_kind":"native-codex","round_pr":"https://forge.example.invalid/demo/repo/pull/31",
                "batch_key":"demo:batch","final_head":"three","host":"writer","review":{"head":"three","verdict":"ACCEPT"},
                "reviews":[{"head":"three","verdict":"ACCEPT"},{"head":"three","verdict":"ACCEPT"}]}),
            json!({"run_kind":"native-codex","round_pr":"31","batch_key":"demo:batch","final_head":"two",
                "reviews":[{"head":"one","verdict":"REQUEST_CHANGES"},{"head":"two","verdict":"REQUEST_CHANGES"}]}),
            json!({"round_pr":"31","batch_key":"demo:outside","reviews":[{"head":"outside","verdict":"ACCEPT"}]}),
            json!({"round_pr":"91","batch_key":"demo:batch","final_head":"unrelated",
                "reviews":[{"head":"outside","verdict":"ACCEPT"}]}),
            json!({"head_sha":"seat-only","role":"review","status":"completed","exit_code":0,
                "served_family":"claude","rendered_review_answer":"VERDICT: PASS","host":"reviewer",
                "requested_model":"review-model"}),
        ];
        let mut charts = Charts::default();
        assert_eq!(
            crate::land_queue::votes::decided_head(&rows[4]),
            Some("seat-only")
        );
        let root = tempfile::tempdir().unwrap();
        for (index, mut row) in rows.into_iter().enumerate() {
            let run = format!("fixture-{index}");
            row["run_id"] = json!(run);
            let path = root.path().join(run);
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("record.json"), row.to_string()).unwrap();
        }
        let env = Env::from([(
            "PLANGRAPH_THROUGHPUT_RUNS".into(),
            root.path().display().to_string(),
        )]);
        let heads = cohort.heads.keys().map(String::as_str).collect();
        let inputs = Inputs::for_heads(&env, &heads).unwrap();
        charts.writers(&cohort, inputs.records.values(), |row| Dimensions {
            computer: row["host"].as_str().map(str::to_owned),
            model: row["requested_model"].as_str().map(str::to_owned),
            ..Dimensions::default()
        });
        assert_eq!(charts.rounds.series.len(), 2);
        assert_eq!(charts.rounds.series[0].values[0].value, 3.0);
        let witnessed = &charts.rounds.series[1];
        assert_eq!(witnessed.dimensions, Dimensions::default());
        assert_eq!(witnessed.values[0].value, 1.0);
        assert_eq!(witnessed.values[0].samples, 1);
        let reason = charts.rounds.reason.as_deref().unwrap();
        assert!(reason.contains("#32"));
        assert!(reason.contains("#33"));
        assert!(reason.contains("not recorded"));
    }
}
