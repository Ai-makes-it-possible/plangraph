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
            if record["run_kind"] != "native-codex" {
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
        for (&pr, part) in &cohort.parts {
            let scoped = records
                .iter()
                .copied()
                .filter(|row| row["round_pr"].as_u64() == Some(pr));
            let anchor = matched.get(part.head.as_str()).copied().flatten();
            // Older writer runs must belong to the batch whose reviewed head landed.
            let bound = scoped
                .clone()
                .find(|row| row["final_head"] == part.head && row["review"]["head"] == part.head);
            let history = anchor.into_iter().chain(scoped.filter(|row| {
                bound.is_some_and(|landed| {
                    std::ptr::eq(*row, landed)
                        || landed["batch_key"].is_string()
                            && row["batch_key"] == landed["batch_key"]
                })
            }));
            let mut witnesses = history
                .flat_map(|row| row["reviews"].as_array().into_iter().flatten())
                .filter(|row| matches!(row["verdict"].as_str(), Some("ACCEPT" | "REQUEST_CHANGES")))
                .filter_map(|row| row["head"].as_str().filter(|head| !head.is_empty()))
                .collect::<BTreeSet<_>>();
            let seat = records.iter().copied().find(|row| {
                row["head_sha"] == part.head
                    && crate::land_queue::votes::decided_head(row).is_some()
            });
            if seat.is_some() {
                witnesses.insert(&part.head);
            }
            let source = anchor.or(seat).or(bound);
            if let Some(source) = source.filter(|_| !witnesses.is_empty()) {
                self.rounds
                    .add(dimensions(source), point(part.at, witnesses.len() as f64));
                note(&mut self.rounds.through, part.at);
            } else {
                missing.push(pr);
            }
        }
        self.review_gaps(missing);
    }

    /// Name unmeasured pull requests even when other pull requests have witnessed reviews.
    pub(super) fn review_gaps(&mut self, gaps: impl IntoIterator<Item = u64>) {
        let gaps: Vec<_> = gaps.into_iter().collect();
        if gaps.is_empty() {
            return;
        }
        let prs = gaps
            .iter()
            .map(|pr| format!("#{pr}"))
            .collect::<Vec<_>>()
            .join(", ");
        let gap = format!("No reviewed heads were available for pull requests {prs}.");
        self.rounds.reason = Some(match self.rounds.reason.take() {
            Some(reason) => format!("{reason} {gap}"),
            None => gap,
        });
    }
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
        let rows = [
            json!({"run_kind":"native-codex","round_pr":31,"final_head":"three","review":{"head":"three","verdict":"ACCEPT"},
                "reviews":[{"head":"one","verdict":"REQUEST_CHANGES"},{"head":"two","verdict":"REQUEST_CHANGES"},
                    {"head":"three","verdict":"ACCEPT"},{"head":"three","verdict":"ACCEPT"}]}),
            json!({"round_pr":91,"final_head":"unrelated","reviews":[{"head":"outside","verdict":"ACCEPT"}]}),
        ];
        let mut charts = Charts::default();
        charts.writers(&cohort, rows.iter(), |_| Dimensions::default());
        assert_eq!(charts.rounds.series[0].values[0].value, 3.0);
        assert_eq!(charts.rounds.series[0].values[0].samples, 1);
        assert_eq!(
            charts.rounds.reason.as_deref(),
            Some("No reviewed heads were available for pull requests #32.")
        );
    }
}
