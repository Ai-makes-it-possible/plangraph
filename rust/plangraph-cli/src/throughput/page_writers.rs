//! Match writer and whole-head review evidence to the verified landing cohort.
use super::*;
use crate::ci_watch::github::same_repository;
use crate::throughput::{run_sessions::session_tags, runs::Inputs};
use pg_worker_core::{
    lane_delete::valid_sha,
    remote_auth::TokenAddress,
    resource_history::harness::writer_role,
    review_split::{self, SeatVerdict},
    review_text,
    run::review_signal::is_origin_copy,
};
use std::cell::{Cell, RefCell};

#[derive(Default)]
pub(super) struct Cohort {
    pub parts: BTreeMap<u64, Part>,
    pub measured_usage: BTreeSet<String>,
}

pub(super) struct Part {
    pub at: i64,
    pub head: String,
    pub items: BTreeSet<String>,
    pub branch: Option<String>,
    pub project: Option<String>,
}

#[derive(Default)]
pub(super) struct Native {
    pub durations: BTreeSet<u64>,
    pub measured_sessions: BTreeSet<String>,
    pub unlinked_usage: usize,
}

/// Derive one project only when the verified item membership is unambiguous.
fn project(items: &BTreeSet<String>) -> Option<String> {
    let mut projects = items.iter().filter_map(|key| key.split_once(':'));
    let (owner, _) = projects.next()?;
    (!owner.is_empty() && projects.all(|(name, _)| name == owner)).then(|| owner.into())
}

impl Charts {
    /// Keep verified PRs once and retrieve supplemental branch evidence by landing and head.
    pub(super) fn read_merges(
        &mut self,
        db: &Connection,
        repo: &str,
        rows: Vec<Value>,
        gaps: Vec<Value>,
        scrub: &impl Fn(Dimensions) -> Dimensions,
    ) -> Cohort {
        let mut cohort = Cohort::default();
        let mut seen = BTreeSet::new();
        let mut ambiguous = BTreeSet::new();
        let conflicts: BTreeSet<_> = gaps
            .iter()
            .filter(|gap| gap["reason"] == "membership_conflict")
            .filter_map(|gap| gap["landed_sha"].as_str())
            .collect();
        let branches = landings::branches(db, repo).unwrap_or_else(|_| {
            self.duration
                .explain("Verified pull request branches could not be read.");
            BTreeMap::new()
        });
        for row in rows {
            let Some(at) = row["landed_at"].as_i64() else {
                continue;
            };
            let sha = row["landed_sha"].as_str().unwrap_or_default();
            for part in row["parts"].as_array().into_iter().flatten() {
                let Some(pr) = part["pr"].as_u64().filter(|pr| *pr > 0) else {
                    continue;
                };
                let items = part["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|item| pg_worker_core::run::record::valid_item_key(item))
                    .map(str::to_owned)
                    .collect();
                let project = project(&items);
                if seen.insert(pr) {
                    self.merged.add(
                        scrub(Dimensions {
                            project: project.clone(),
                            ..Dimensions::default()
                        }),
                        point(at, 1.0),
                    );
                    note(&mut self.merged.through, at);
                }
                if conflicts.contains(sha) {
                    ambiguous.insert(pr);
                    continue;
                }
                let Some(head) = part["head"].as_str() else {
                    continue;
                };
                let branch = branches
                    .get(sha)
                    .and_then(|by_part| by_part.get(&(pr, head.to_owned())))
                    .map(String::as_str)
                    .or_else(|| part["source_receipt"]["head_branch"].as_str())
                    .filter(|branch| !branch.is_empty())
                    .map(str::to_owned);
                let entry = cohort.parts.entry(pr).or_insert_with(|| Part {
                    at,
                    head: head.into(),
                    items,
                    branch,
                    project,
                });
                if entry.head != head {
                    ambiguous.insert(pr);
                }
            }
        }
        if !ambiguous.is_empty() {
            cohort.parts.retain(|pr, _| !ambiguous.contains(pr));
            let reason = format!(
                "Pull requests with conflicting landing evidence: {}.",
                ambiguous.len()
            );
            self.duration.explain(&reason);
            self.rounds.explain(&reason);
        }
        cohort
    }

    /// Load the existing run records once, keeping valid measurements through a bad file.
    pub(super) fn read_writers(
        &mut self,
        home: &Path,
        env: &Env,
        repo: &str,
        cohort: &Cohort,
        scrub: &impl Fn(Dimensions) -> Dimensions,
        dimensions: &impl Fn(&Value) -> Dimensions,
    ) -> Native {
        if cohort.parts.is_empty() && cohort.measured_usage.is_empty() {
            return Native::default();
        }
        if cohort.parts.is_empty() {
            let measured = cohort.measured_usage.iter().map(String::as_str).collect();
            if let Ok(inputs) = Inputs::for_heads(env, &measured) {
                return self.writers(
                    cohort,
                    inputs.writers(),
                    &BTreeMap::new(),
                    repo,
                    scrub,
                    dimensions,
                );
            }
        }
        let heads: BTreeSet<_> = cohort
            .parts
            .values()
            .map(|part| part.head.as_str())
            .collect();
        let whole = RefCell::new(BTreeMap::<u64, BTreeSet<String>>::new());
        let unreadable = Cell::new(false);
        let inputs = Inputs::load_records(
            env,
            |record| {
                if let Some(head) = whole_seat(record) {
                    let numbered = pr_number(record, repo);
                    for (&pr, part) in &cohort.parts {
                        // The landed head alone can bind a legacy unnumbered vote.
                        if (numbered == Some(pr)
                            || record["round_pr"].is_null() && part.head == head)
                            && runs::seconds(&record["ended"]).is_none_or(|end| end <= part.at)
                        {
                            whole
                                .borrow_mut()
                                .entry(pr)
                                .or_default()
                                .insert(head.to_owned());
                        }
                    }
                }
                record["final_head"].as_str().is_some_and(|head| {
                    heads.contains(head) || cohort.measured_usage.contains(head)
                }) || pr_number(record, repo).is_some_and(|pr| cohort.parts.contains_key(&pr))
            },
            false,
            |_| {
                unreadable.set(true);
                Ok(())
            },
        )
        .unwrap_or_default();
        if unreadable.get() || runs::roots(env).next().is_none() {
            let reason =
                "Some spawner run records are unavailable or their roots are not configured.";
            self.duration.explain(reason);
            self.rounds.explain(reason);
        }

        let mut whole = whole.into_inner();
        let state = home.join(".local/state/plangraph");
        for (&pr, part) in &cohort.parts {
            let head = &part.head;
            match review_split::read_review_join(&state, head) {
                Ok(Some(receipt))
                    if review_split::validate_review_join(&receipt, head, &[])
                        == Ok(SeatVerdict::Pass) =>
                {
                    whole.entry(pr).or_default().insert(head.clone());
                }
                Err(_) if valid_sha(head) => self
                    .rounds
                    .explain("A stored joined review could not be read."),
                _ => {}
            }
        }
        self.writers(cohort, inputs.writers(), &whole, repo, scrub, dimensions)
    }

    /// Join starts and review history independently; only a plotted start can replace a fallback.
    pub(super) fn writers<'a>(
        &mut self,
        cohort: &Cohort,
        records: impl Iterator<Item = &'a Value>,
        whole: &BTreeMap<u64, BTreeSet<String>>,
        repo: &str,
        scrub: &impl Fn(Dimensions) -> Dimensions,
        dimensions: &impl Fn(&Value) -> Dimensions,
    ) -> Native {
        let records: Vec<_> = records
            .filter(|row| {
                row["run_kind"] == "native-codex"
                    && !is_origin_copy(row)
                    && row["role"].as_str().is_none_or(writer_role)
            })
            .collect();
        let mut native = Native::default();
        let mut usage_writers = BTreeMap::new();
        for row in &records {
            if let Some(head) =
                accepted_head(row).filter(|head| cohort.measured_usage.contains(*head))
            {
                if row["round_pr"].is_null() || pr_number(row, repo).is_some() {
                    usage_writers
                        .entry(head)
                        .and_modify(|writer| *writer = None)
                        .or_insert(Some(*row));
                }
            }
        }
        native.measured_sessions.extend(
            usage_writers
                .values()
                .flatten()
                .flat_map(|row| session_tags(row)),
        );
        native.unlinked_usage = cohort.measured_usage.len()
            - usage_writers
                .values()
                .flatten()
                .filter(|row| session_tags(row).next().is_some())
                .count();
        let mut missing = 0;
        let mut partial = 0;
        for (&pr, part) in &cohort.parts {
            let belongs = |row: &Value| pr_number(row, repo) == Some(pr);
            let mut anchors = records.iter().copied().filter(|row| {
                accepted_head(row) == Some(part.head.as_str())
                    && (row["round_pr"].is_null() || belongs(row))
            });
            let anchor = anchors.next().filter(|_| anchors.next().is_none());
            let labels = || {
                let mut dim = anchor.map_or_else(Dimensions::default, dimensions);
                dim.project = part.project.clone().or(dim.project);
                scrub(dim)
            };
            if let Some(start) = anchor
                .and_then(|record| runs::seconds(&record["started"]))
                .filter(|start| (0..=part.at).contains(start))
            {
                self.duration
                    .add(labels(), point(part.at, (part.at - start) as f64));
                note(&mut self.duration.through, part.at);
                native.durations.insert(pr);
            }

            let mut witnesses: BTreeSet<_> = whole
                .get(&pr)
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect();
            for row in records.iter().copied().filter(|row| belongs(row)) {
                witnesses.extend(reviewed_heads(row, part.at));
            }
            if let Some(anchor) = anchor {
                // A legacy anchor proves its own landed head, without a PR history join.
                witnesses.extend(reviewed_heads(anchor, part.at).filter(|head| *head == part.head));
            }
            if witnesses.is_empty() {
                missing += 1;
            } else {
                self.rounds
                    .add(labels(), point(part.at, witnesses.len() as f64));
                note(&mut self.rounds.through, part.at);
                partial += usize::from(anchor.is_none());
            }
        }
        if missing > 0 {
            self.rounds.explain(&format!(
                "Landed pull requests without recorded whole-head reviews: {missing}."
            ));
        }
        if partial > 0 {
            self.rounds.explain(&format!("Landed pull requests with review evidence and no matching writer record: {partial}."));
        }
        native
    }
}

/// Require an actual GitHub repository and PR number on historical writer records.
fn pr_number(record: &Value, repo: &str) -> Option<u64> {
    let (url, number) = record["round_pr"].as_str()?.trim().rsplit_once("/pull/")?;
    let address = TokenAddress::parse(url)?;
    let (owner, name) = address.repository();
    (address.host().eq_ignore_ascii_case("github.com")
        && same_repository(&format!("{owner}/{name}"), repo))
    .then(|| number.parse::<u64>().ok().filter(|number| *number > 0))?
}

/// An accepted final review can identify the writer whose start the chart measures.
fn accepted_head(record: &Value) -> Option<&str> {
    let head = record["final_head"].as_str()?;
    (record["review"]["head"] == head && record["review"]["verdict"] == "ACCEPT").then_some(head)
}

/// Read verified complete outcomes, deduplicated by head after joining to a PR.
fn reviewed_heads(record: &Value, landed: i64) -> impl Iterator<Item = &str> {
    record["reviews"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&record["review"]))
        .filter(move |row| runs::seconds(&row["accepted_at"]).is_none_or(|at| at <= landed))
        .filter_map(reviewed_result)
}

/// Split reviews contribute only when the shared join validator verifies the whole head.
fn reviewed_result(row: &Value) -> Option<&str> {
    let head = row["head"].as_str().filter(|head| valid_sha(head))?;
    let verdict = match row["verdict"].as_str()? {
        "ACCEPT" => SeatVerdict::Pass,
        "REQUEST_CHANGES" => SeatVerdict::RequestChanges,
        _ => return None,
    };
    let proof = &row["review_parts_receipt"];
    if row["seat_group"].is_null()
        && row["review_group"].is_null()
        && row["seat_run_ids"].is_null()
        && proof.is_null()
    {
        return Some(head);
    }
    let (manifest, joined) = review_split::inspected_review_join(proof, head, &[]).ok()?;
    (joined.verdict == verdict && joined.covered.len() == manifest.parts.len()).then_some(head)
}

/// Verify a completed unscoped reviewer using the same answer checks as queue votes.
fn whole_seat(record: &Value) -> Option<&str> {
    if record["role"] != "review"
        || !record["review_group"].is_null()
        || !record["review_shadow_for"].is_null()
        || is_origin_copy(record)
    {
        return None;
    }
    review_text::stated_identity(&record["served_family"])?;
    let answer = review_text::record_answer(record)?;
    let verdict = review_text::completed_seat_verdict(record, &answer)?.verdict();
    (verdict == SeatVerdict::Pass
        || verdict == SeatVerdict::RequestChanges
            && !crate::review::part_report::findings(record).is_empty())
    .then(|| record["head_sha"].as_str().filter(|head| valid_sha(head)))?
}
