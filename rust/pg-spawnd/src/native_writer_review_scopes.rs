//! Route mixed writer heads as exact commit comparisons and join their verdicts.
pub(super) use super::join::{finish_partial, join_comparisons};
use super::{launch::ReviewLaunch, Host, ReaderSettings};
use crate::{late_review, native_writer_host::review_route::ReviewPreview};
use pg_worker_core::{
    run::record_io::atomic_write_private,
    writer_families::{self, RangeFamilies},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
};
pub(super) struct CommitScope {
    pub base: String,
    pub head: String,
    pub families: Vec<String>,
    pub merge: bool,
    pub commits: Vec<String>,
}
/// A single reviewed comparison, with the policy and artifact paths of the whole round.
pub(super) struct Comparison<'a> {
    pub card: &'a Value,
    pub range: (&'a str, &'a str),
    pub admission_head: &'a str,
    pub paths: &'a [String],
    pub local: bool,
    pub families: &'a [String],
    pub readers: &'a ReaderSettings,
    pub prompt: &'a str,
    pub pending: &'a Path,
    pub tag: &'a str,
    pub max_min: u32,
    pub mixed: bool,
}
impl Host {
    /// Group contiguous commits with the same writers and leave mechanical merges out.
    pub(super) fn review_commit_scopes(
        &self,
        base: &str,
        head: &str,
        upstream: &[&str],
        commits: RangeFamilies,
    ) -> Result<(Vec<String>, Vec<CommitScope>), String> {
        let mut by_sha: BTreeMap<_, _> = commits.per_commit.into_iter().collect();
        let range = format!("{base}..{head}");
        let excluded: Vec<_> = upstream.iter().map(|sha| format!("^{sha}")).collect();
        let mut args = vec![
            "--no-replace-objects",
            "rev-list",
            "--reverse",
            "--topo-order",
            "--parents",
            &range,
        ];
        args.extend(excluded.iter().map(String::as_str));
        args.push("--");
        let rows = self.git(&args)?;
        let mut scopes: Vec<CommitScope> = Vec::new();
        for row in rows.lines() {
            let mut fields = row.split_whitespace();
            let sha = fields.next().ok_or("review commit identity missing")?;
            let parent = fields.next().ok_or("review commit parent missing")?;
            let parents = fields.count() + 1;
            let merge = parents == 2;
            let mut authors = by_sha
                .remove(sha)
                .ok_or("review commit attribution missing")?;
            if merge
                && self
                    .git(&[
                        "--no-replace-objects",
                        "show",
                        "--format=",
                        "--remerge-diff",
                        sha,
                        "--",
                    ])?
                    .is_empty()
            {
                continue;
            }
            if authors.is_empty() {
                authors.extend(commits.models.iter().cloned());
            }
            let families: Vec<_> = authors.into_iter().collect();
            if let Some(last) = scopes.last_mut().filter(|last| {
                parents == 1 && !last.merge && last.head == parent && last.families == families
            }) {
                last.head = sha.into();
                last.commits.push(sha.into());
            } else {
                scopes.push(CommitScope {
                    base: parent.into(),
                    head: sha.into(),
                    families,
                    merge,
                    commits: vec![sha.into()],
                });
            }
        }
        if !by_sha.is_empty() || scopes.is_empty() {
            return Err("review has incomplete commit coverage".into());
        }
        let authors: BTreeSet<_> = scopes
            .iter()
            .flat_map(|scope| scope.families.iter().cloned())
            .collect();
        let families: Vec<_> = authors
            .iter()
            .cloned()
            .chain(commits.models)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if scopes
            .iter()
            .all(|scope| !scope.merge && scope.families == scopes[0].families)
        {
            scopes.clear();
        }
        Ok((families, scopes))
    }

    /// Ask the planner for each required reader in order. A second seat fences the first.
    pub(super) fn review_comparison(
        &self,
        comparison: Comparison<'_>,
        command: impl Fn(Command) -> Command,
    ) -> Result<Value, String> {
        let Comparison {
            card,
            range: (base, scope_head),
            admission_head: head,
            families,
            readers,
            prompt,
            pending,
            tag,
            max_min,
            ..
        } = comparison;
        let mut card = card.clone();
        card["native_writer_review_order"] = json!(readers.order());
        let command = |process| {
            let mut process = command(process);
            if comparison.mixed {
                process.env_remove("PLANGRAPH_SPAWN_ITEM");
            }
            if comparison.local {
                process.env(
                    "PLANGRAPH_PLACED_HOST",
                    card["native_review_owner"].as_str().unwrap_or_default(),
                );
            }
            process
        };
        let mut identity_card = card.clone();
        identity_card
            .as_object_mut()
            .unwrap()
            .remove("native_review_ticket");
        let mut pair = super::super::review_route::requires_pair(&card);
        let prompt_path = self.reviews.join(if comparison.mixed {
            format!("review-{tag}-{scope_head}.prompt.txt")
        } else {
            format!("review-{tag}.prompt.txt")
        });
        atomic_write_private(&prompt_path, prompt.as_bytes()).map_err(|error| error.to_string())?;
        let mut results = Vec::<Value>::new();
        for index in 0..2 {
            if index == 1 && !pair {
                break;
            }
            let required = (index == 0 && comparison.mixed && !pair)
                .then(|| reciprocal_family(families))
                .flatten();
            let excluded = families
                .iter()
                .cloned()
                .chain(
                    results
                        .iter()
                        .filter_map(|result| result["reader_family"].as_str().map(str::to_owned)),
                )
                .collect::<Vec<_>>();
            let request = json!({"range":[base,scope_head],"head":head,"card":identity_card,
                "excluded":excluded,"required":required,"position":index+1,"prompt":prompt});
            let digest = format!("{:x}", Sha256::digest(request.to_string().as_bytes()));
            let legacy = pending;
            let pending = pending.with_extension(format!("{digest}.json"));
            let ready = pending.with_extension("ready.json");
            let mut launch_card = card.clone();
            launch_card["native_review_scope_writers"] = json!(families);
            if comparison.local {
                launch_card["native_review_local"] = json!(true);
            }
            let mut recovered = late_review::recover_scoped(&self.state, &pending, head)?;
            if recovered.is_none() && index == 0 && !comparison.mixed {
                recovered = self.recover_legacy_review(legacy, head, families, pair)?;
            }
            let result = if let Some(result) = recovered {
                pair |= result["comparison_pair"] == true;
                Ok(result)
            } else {
                let preview = if self.review_override.is_some() {
                    ReviewPreview::Routed(json!({}))
                } else {
                    self.review_preflight(
                        &mut command(self.command(&self.review_cli[0])),
                        &self.repo,
                        &launch_card,
                        families,
                        head,
                    )?
                };
                let mut plan = match preview {
                    ReviewPreview::Routed(plan) => plan,
                    ReviewPreview::Deferred(waiting) => {
                        return super::join::comparison_wait(
                            &self.reviews,
                            &comparison,
                            index,
                            results,
                            waiting,
                        )
                    }
                    ReviewPreview::Placement(plan) => plan,
                };
                pair |= planned_pair(&plan);
                if !comparison.local
                    && (pair
                        || plan["placement"]["overflow_remote"] == true
                            && (comparison.mixed || readers.ordered()))
                    && plan["legs"].as_array().is_none_or(Vec::is_empty)
                {
                    if let Some(placed) = self.placed_review_route(
                        &plan["placement"],
                        &launch_card,
                        comparison.paths,
                        families,
                    )? {
                        plan = placed;
                    }
                }
                pair |= planned_pair(&plan);
                if self.review_override.is_none()
                    && (comparison.local || pair || comparison.mixed || readers.ordered())
                    && plan["legs"].as_array().is_none_or(Vec::is_empty)
                {
                    return super::join::comparison_wait(
                        &self.reviews,
                        &comparison,
                        index,
                        results,
                        json!({"head":head,"reason":"no admitted reader available for comparison",
                            "causes":plan["skipped"]}),
                    );
                }
                if pair && self.review_override.is_some() {
                    return Err("review_leg_conflicts_with_required_review_pair".into());
                }
                launch_card["native_review_comparison_pair"] = json!(pair);
                let start = |pin, expected: &str| {
                    self.launch_native_review(
                        ReviewLaunch {
                            card: &launch_card,
                            head,
                            paths: comparison.paths,
                            families: &excluded,
                            pin,
                            enforce_family: expected,
                            try_next: pin.is_some() && self.review_override.is_none(),
                            prompt_path: &prompt_path,
                            pending: &pending,
                            max_min,
                        },
                        command,
                    )
                };
                if let Some((leg, reason)) = &self.review_override {
                    start(
                        Some((leg.as_str(), reason.as_str())),
                        required.unwrap_or(""),
                    )
                } else if !pair && !comparison.mixed && !readers.ordered() && !comparison.local {
                    start(None, "")
                } else {
                    let python = || {
                        let mut process =
                            writer_families::python_command(self.python_src.as_deref());
                        process.env("PATH", &self.tool_path);
                        process
                    };
                    let candidates = crate::cli_review::comparison_seat(
                        &plan,
                        &excluded,
                        required.filter(|_| !pair),
                        pair,
                        readers.order(),
                        &python,
                    )?;
                    let mut causes = Vec::new();
                    let mut answer = None;
                    for (leg, family) in candidates {
                        let result =
                            match start(Some((leg, "native writer comparison route")), &family) {
                                Ok(result) => result,
                                Err(reason) => {
                                    return finish_partial(
                                        head,
                                        results,
                                        Err(reason),
                                        &self.reviews,
                                        tag,
                                        false,
                                    )
                                }
                            };
                        if result["status"] != "reader_unavailable" {
                            answer = Some(result);
                            break;
                        }
                        causes.push(json!({"leg":leg,"reason":result["reason"],
                            "next_try":result["next_try"]}));
                    }
                    Ok(answer.unwrap_or_else(|| {
                        json!({"status":"reader_unavailable","head":head,
                        "reason":"no admitted reader available for comparison","causes":causes})
                    }))
                }
            };
            let mut result = match result {
                Ok(result)
                    if matches!(
                        result["verdict"].as_str(),
                        Some("ACCEPT" | "REQUEST_CHANGES")
                    ) =>
                {
                    result
                }
                Ok(result)
                    if matches!(
                        result["status"].as_str(),
                        Some("reader_unavailable" | "review_running")
                    ) =>
                {
                    return super::join::comparison_wait(
                        &self.reviews,
                        &comparison,
                        index,
                        results,
                        result,
                    );
                }
                other => return finish_partial(head, results, other, &self.reviews, tag, false),
            };
            if result["seat_group"].is_string() && !comparison.mixed {
                if let Some(seats) = result["seats"].as_array_mut() {
                    for seat in seats {
                        seat["comparison_base"] = json!(base);
                        seat["comparison_head"] = json!(head);
                    }
                }
                late_review::save_pending(&ready, &result)?;
                return Ok(result);
            }
            if result["head"] != head || !result["reader_family"].is_string() {
                return Err(
                    "review comparison receipt has a different commit or no reader family".into(),
                );
            }
            result["comparison_base"] = json!(base);
            result["comparison_head"] = json!(scope_head);
            result["comparison_pair"] = json!(pair);
            result["comparison_position"] = json!(index + 1);
            let id = result["run_id"]
                .as_str()
                .filter(|id| pg_worker_core::run::record::valid_run_id(id))
                .ok_or("review comparison receipt has no valid run id")?;
            let path = self.reviews.join(format!("{tag}-{id}.txt"));
            atomic_write_private(
                &path,
                result["text"].as_str().unwrap_or_default().as_bytes(),
            )
            .map_err(|error| error.to_string())?;
            result["path"] = json!(path);
            late_review::save_pending(&ready, &result)?;
            results.push(result);
        }
        if results.len() == 1 {
            return Ok(results.remove(0));
        }
        join_comparisons(head, results, &self.reviews, tag, false)
    }
}

/// Recognize an independently ordered pair required by the planner.
fn planned_pair(plan: &Value) -> bool {
    plan["reasons"].as_array().is_some_and(|reasons| {
        reasons
            .iter()
            .any(|reason| reason == "required_review_pair")
    })
}

/// The first reader of a reciprocal comparison is chosen by the authors of its commits.
fn reciprocal_family(families: &[String]) -> Option<&'static str> {
    match families {
        [only] if only == "anthropic" => Some("openai"),
        [only] if only == "openai" => Some("anthropic"),
        _ => None,
    }
}

#[cfg(all(test, unix))]
#[path = "native_writer_review_scope_tests.rs"]
mod tests;
