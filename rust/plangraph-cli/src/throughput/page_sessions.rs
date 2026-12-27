//! Plot the unmatched harness sessions and cautiously join a writer to its landing.
use super::*;
use crate::throughput::run_sessions::Sessions;
use pg_worker_core::resource_history::harness::writer_role;

impl Charts {
    /// Use the most recent observed token total once per session and role. Attribute a start
    /// only when a branch or item identifies one PR and one writer preceded its merge.
    pub(super) fn harness_sessions(
        &mut self,
        cohort: &Cohort,
        sessions: Sessions,
        window: RangeInclusive<i64>,
        scope: Dimensions,
        spawner_heads: &BTreeSet<&str>,
        scrub: impl Fn(Dimensions) -> Dimensions,
    ) {
        let mut candidates: BTreeMap<u64, Option<(Dimensions, i64)>> = BTreeMap::new();
        for (host, row) in sessions.rows {
            let project = row
                .item
                .as_deref()
                .and_then(|item| item.split_once(':'))
                .map(|(name, _)| name.to_owned())
                .or_else(|| scope.project.clone());
            let dimensions = scrub(Dimensions {
                computer: Some(host),
                model: row.model.clone(),
                label: row.role.clone(),
                project,
            });
            if let Some((at, tokens)) = row.last.filter(|at| window.contains(at)).zip(row.tokens) {
                self.tokens
                    .add(dimensions.clone(), point(at, tokens.total as f64));
                note(&mut self.tokens.through, at);
            }
            let Some(started) = row
                .started
                .filter(|_| row.role.as_deref().is_some_and(writer_role))
            else {
                continue;
            };
            let mut parts = cohort.parts.iter().filter(|(_, part)| match &part.branch {
                Some(branch) => row.branch.as_ref() == Some(branch),
                None => row
                    .item
                    .as_ref()
                    .is_some_and(|item| part.items.contains(item)),
            });
            let Some((&pr, part)) = parts.next() else {
                continue;
            };
            if parts.next().is_none()
                && part.at >= started
                && !spawner_heads.contains(part.head.as_str())
            {
                candidates
                    .entry(pr)
                    .and_modify(|candidate| *candidate = None)
                    .or_insert(Some((dimensions, part.at - started)));
            }
        }
        for (pr, candidate) in candidates {
            if let Some((dimensions, seconds)) = candidate {
                let at = cohort.parts[&pr].at;
                self.duration.add(dimensions, point(at, seconds as f64));
                note(&mut self.duration.through, at);
            }
        }
        if sessions.incomplete {
            self.session_gap("Some host session inventories were incomplete or unavailable.");
        }
    }

    /// Preserve a session coverage problem beside any existing source diagnosis.
    pub(super) fn session_gap(&mut self, gap: &str) {
        self.tokens.reason = Some(match self.tokens.reason.take() {
            Some(reason) => format!("{reason} {gap}"),
            None => gap.into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::resource_history::harness::{Session, Tokens};
    use serde_json::json;

    /// Record one unambiguous branch-to-merge start and preserve a review's separate token usage.
    #[test]
    fn telemetry_sessions_plot_unmatched_writer_duration_and_role_usage() {
        let mut cohort = Cohort::default();
        let branch = Some("codex/batch-fixture".to_owned());
        cohort.add(
            1,
            150,
            "fixture",
            &json!({"source_receipt":{"head_branch":branch}}),
        );
        let entry = |role: &str, total| {
            (
                "fixture".into(),
                Session {
                    started: Some(100),
                    last: Some(145),
                    branch: branch.clone(),
                    role: Some(role.into()),
                    tokens: Some(Tokens {
                        total,
                        ..Tokens::default()
                    }),
                    ..Session::default()
                },
            )
        };
        let sessions = Sessions {
            rows: vec![entry("implement", 12), entry("review", 3)],
            incomplete: false,
            joined: BTreeMap::new(),
        };
        let mut charts = Charts::default();
        charts.harness_sessions(
            &cohort,
            sessions,
            0..=200,
            Dimensions::default(),
            &BTreeSet::new(),
            std::convert::identity,
        );
        assert_eq!(charts.duration.series[0].values[0].value, 50.0);
        assert_eq!(charts.duration.series.len(), 1);
        assert_eq!(charts.tokens.series.len(), 2);
        assert_eq!(
            charts.tokens.series[1].dimensions.label.as_deref(),
            Some("review")
        );
        assert_eq!(charts.tokens.series[1].values[0].value, 3.0);
    }
}
