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
    fs,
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
    pub portable_origin: Option<&'a str>,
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
            let merge = fields.next().is_some();
            let mut authors = by_sha
                .remove(sha)
                .ok_or("review commit attribution missing")?;
            if merge
                && fields.next().is_none()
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
                !merge && !last.merge && last.head == parent && last.families == families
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
            .all(|scope| scope.families == scopes[0].families)
        {
            scopes.clear();
        }
        Ok((families, scopes))
    }

    /// Run readers through spawner admission and retain finished seats while others wait.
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
            mixed,
            ..
        } = comparison;
        let pair = crate::native_writer_host::review_route::requires_pair(card);
        if pair && self.review_override.is_some() {
            return Err("review_leg_conflicts_with_required_review_pair".into());
        }
        let gpt = mixed && !families.iter().any(|family| family == "openai");
        let ordered = readers.ordered() || gpt;
        let total = if pair && ordered && !gpt { 2 } else { 1 };
        let compound = mixed || ordered;
        let prompt_path = self.reviews.join(if mixed {
            format!("review-{tag}-{scope_head}.prompt.txt")
        } else {
            format!("review-{tag}.prompt.txt")
        });
        atomic_write_private(&prompt_path, prompt.as_bytes()).map_err(|error| error.to_string())?;
        let mut results = Vec::<Value>::new();
        for index in 0..total {
            // A seat slot belongs to a comparison and round even when its route changes.
            let scoped;
            let pending = if compound {
                let basis = json!([
                    pending.file_name(),
                    base,
                    scope_head,
                    head,
                    families,
                    pair,
                    index,
                    prompt
                ]);
                let digest = Sha256::digest(basis.to_string().as_bytes());
                scoped = pending.with_extension(format!("{digest:x}.json"));
                scoped.as_path()
            } else {
                pending
            };
            let saved = pending.with_extension("seat.json");
            let stored = if compound {
                match fs::read(&saved) {
                    Ok(bytes) => Some(
                        serde_json::from_slice::<Value>(&bytes)
                            .map_err(|error| error.to_string())?,
                    ),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error.to_string()),
                }
            } else {
                None
            };
            let result = if let Some(result) = stored {
                Ok(result)
            } else if let Some(result) = late_review::recover(&self.state, pending, head)? {
                Ok(result)
            } else {
                let excluded =
                    families
                        .iter()
                        .cloned()
                        .chain(results.iter().filter_map(|result| {
                            result["reader_family"].as_str().map(str::to_owned)
                        }))
                        .collect::<Vec<_>>();
                self.route_comparison(&comparison, &excluded, pending, &prompt_path, &command)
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
                other => return finish_partial(head, results, other, &self.reviews, tag, false),
            };
            if result["head"] != head {
                return Err("review comparison receipt names another commit".into());
            }
            if mixed {
                result["comparison_base"] = json!(base);
                result["comparison_head"] = json!(scope_head);
            }
            if compound {
                atomic_write_private(&saved, result.to_string().as_bytes())
                    .map_err(|error| error.to_string())?;
            }
            let id = result["run_id"].as_str().unwrap_or("run-unknown");
            let path = self.reviews.join(format!("{tag}-{id}.txt"));
            let text = result["text"].as_str().unwrap_or_default();
            atomic_write_private(&path, text.as_bytes()).map_err(|error| error.to_string())?;
            result["path"] = json!(path);
            results.push(result);
            // Placement returns a group whose independent seats have already been checked.
            if results[0]["seat_group"].is_string() {
                break;
            }
        }
        if results.len() == 1 {
            return Ok(results.remove(0));
        }
        join_comparisons(head, results, &self.reviews, tag, false)
    }

    /// Preview on the current worker and let the spawner place a movable review.
    fn route_comparison(
        &self,
        comparison: &Comparison<'_>,
        excluded: &[String],
        pending: &Path,
        prompt_path: &Path,
        command: &impl Fn(Command) -> Command,
    ) -> Result<Value, String> {
        let Comparison {
            card,
            range: (base, _),
            admission_head: head,
            readers,
            max_min,
            mixed,
            ..
        } = *comparison;
        let gpt = mixed && !comparison.families.iter().any(|family| family == "openai");
        let pair = crate::native_writer_host::review_route::requires_pair(card);
        let mut card = card.clone();
        if readers.ordered() {
            card["native_writer_review_order"] = json!(readers.order());
        }
        let transfer = if let Some(origin) = comparison.portable_origin.filter(|origin| {
            !pg_worker_core::git::merges_cleanly(
                &self.cwd,
                origin,
                head,
                std::time::Duration::from_secs(10),
            )
        }) {
            Some(super::transfer::stage(
                &self.cwd,
                &self.reviews,
                (base, head),
                origin,
                comparison.prompt,
                &mut card,
            )?)
        } else {
            None
        };
        let spawn_command = |process| {
            let mut process = command(process);
            if transfer.is_some() {
                process.env_remove("PLANGRAPH_PLACED_HOST");
            }
            process
        };
        let route = if self.review_override.is_some() && !mixed {
            ReviewPreview::Placement
        } else {
            self.review_preflight(
                &mut spawn_command(self.command(&self.review_cli[0])),
                &self.repo,
                &card,
                comparison.families,
                head,
            )?
        };
        let (plan, placed) = match route {
            ReviewPreview::Deferred(result) => return Ok(result),
            ReviewPreview::Routed(plan) => (plan, false),
            ReviewPreview::Placement => (Value::Null, true),
        };
        let policy_pair = plan["reasons"].as_array().is_some_and(|reasons| {
            reasons
                .iter()
                .any(|reason| reason == "required_review_pair")
        });
        let start = |pin, enforce_family, require_pair, try_next| {
            self.launch_native_review(
                ReviewLaunch {
                    card: &card,
                    head,
                    paths: comparison.paths,
                    families: excluded,
                    pin,
                    enforce_family,
                    require_pair,
                    try_next,
                    prompt_path,
                    pending,
                    max_min,
                },
                spawn_command,
            )
        };
        if let Some((pin, reason)) = &self.review_override {
            if policy_pair {
                return Err("review_leg_conflicts_with_required_review_pair".into());
            }
            if !placed
                && !plan["legs"].as_array().is_some_and(|legs| {
                    legs.iter()
                        .any(|leg| leg["id"] == pin.as_str() && leg["tool_mode"] == "tools")
                })
            {
                return Err("pinned reviewer is outside the commit's admitted route".into());
            }
            return start(
                Some((pin, reason)),
                mixed.then_some(if gpt { "openai" } else { "" }),
                false,
                false,
            );
        }
        if placed || (!readers.ordered() && !gpt) || (gpt && pair) || (policy_pair && !pair) {
            return start(
                None,
                mixed.then_some(if gpt { "openai" } else { "" }),
                pair || policy_pair,
                false,
            );
        }
        let python = || {
            let mut command = writer_families::python_command(self.python_src.as_deref());
            command.env("PATH", &self.tool_path);
            command
        };
        let candidates = readers.pins(
            &plan,
            excluded,
            crate::native_writer_host::review_route::credential_review(&card),
            &python,
        )?;
        let mut causes = Vec::new();
        for (leg, family) in candidates
            .iter()
            .filter(|(_, family)| !gpt || family == "openai")
        {
            let result = start(
                Some((leg, "native_writer_review reader preference")),
                Some(family),
                false,
                true,
            )?;
            if result["status"] != "reader_unavailable" {
                return Ok(result);
            }
            causes.push(json!({"leg":leg,"reason":result["reason"]}));
        }
        if causes.is_empty() {
            return Ok(json!({"status":"deferred_to_batch_seat","head":head,
                "causes":[{"reason":"no eligible repository reader for comparison"}]}));
        }
        Ok(json!({"status":"deferred_to_batch_seat","head":head,"causes":causes}))
    }
}
#[cfg(all(test, unix))]
#[path = "native_writer_review_scope_tests.rs"]
mod tests;
