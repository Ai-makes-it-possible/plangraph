//! Route mixed writer heads as exact commit comparisons and join their verdicts.
use super::{launch::ReviewLaunch, review_group, Host, ReaderSettings, ReviewPreview};
use crate::late_review;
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
}

/// A single reviewed comparison, with the policy and artifact paths of the whole round.
pub(super) struct Comparison<'a> {
    pub card: &'a Value,
    pub range: (&'a str, &'a str),
    pub families: &'a [String],
    pub readers: &'a ReaderSettings,
    pub route: ReviewPreview,
    pub prompt: &'a str,
    pub pending: &'a Path,
    pub tag: &'a str,
    pub round: u64,
    pub max_min: u32,
    pub mixed: bool,
}

impl Host {
    /// Use native-writer attribution for unlabelled commits and retain proven family sets.
    pub(super) fn review_commit_scopes(
        &self,
        base: &str,
        head: &str,
        commits: RangeFamilies,
    ) -> Result<(Vec<String>, Vec<CommitScope>), String> {
        let mut by_sha: BTreeMap<_, _> = commits.per_commit.into_iter().collect();
        let families: BTreeSet<_> = by_sha
            .values()
            .flat_map(|names| {
                if names.is_empty() {
                    &commits.models
                } else {
                    names
                }
            })
            .cloned()
            .collect();
        if families.len() <= 1 {
            return Ok((families.into_iter().collect(), Vec::new()));
        }
        let mut scopes = Vec::new();
        let rows = self.git(&[
            "--no-replace-objects",
            "rev-list",
            "--reverse",
            "--topo-order",
            "--parents",
            &format!("{base}..{head}"),
            "--",
        ])?;
        for row in rows.lines() {
            let mut fields = row.split_whitespace();
            let sha = fields.next().ok_or("review commit identity missing")?;
            let parent = fields.next().ok_or("review commit parent missing")?;
            let merge = fields.next().is_some();
            let mut authors = by_sha
                .remove(sha)
                .ok_or("review commit attribution missing")?;
            if authors.is_empty() {
                authors.extend(families.iter().cloned());
            }
            let changed =
                self.git_output(&["--no-replace-objects", "diff", "--quiet", parent, sha, "--"])?;
            match changed.status.code() {
                Some(0) => continue,
                Some(1) => {}
                _ => return Err(format!("cannot measure review commit {sha}")),
            }
            scopes.push(CommitScope {
                base: parent.into(),
                head: sha.into(),
                families: authors.into_iter().collect(),
                merge,
            });
        }
        if !by_sha.is_empty() || scopes.is_empty() {
            return Err("mixed review has incomplete commit coverage".into());
        }
        Ok((families.into_iter().collect(), scopes))
    }

    /// Run the configured readers through spawner admission and keep finished compound seats
    /// available while another seat is still running.
    pub(super) fn review_comparison(
        &self,
        comparison: Comparison<'_>,
        command: impl Fn(Command) -> Command,
    ) -> Result<Value, String> {
        let Comparison {
            card,
            range: (base, head),
            families,
            readers,
            route,
            prompt,
            pending,
            tag,
            round,
            max_min,
            mixed,
        } = comparison;
        let python = || {
            let mut command = writer_families::python_command(self.python_src.as_deref());
            command.env("PATH", &self.tool_path);
            command
        };
        let mut configured = Vec::new();
        let mut pair = crate::native_writer_host::review_route::requires_pair(card);
        match route {
            ReviewPreview::Deferred(result) => return Ok(result),
            ReviewPreview::Routed(plan) => {
                pair |= plan["reasons"].as_array().is_some_and(|reasons| {
                    reasons
                        .iter()
                        .any(|reason| reason == "required_review_pair")
                });
                if let Some((pin, _)) = &self.review_override {
                    if !plan["legs"].as_array().is_some_and(|legs| {
                        legs.iter()
                            .any(|leg| leg["id"] == pin.as_str() && leg["tool_mode"] == "tools")
                    }) {
                        return Err("pinned reviewer is outside the commit's admitted route".into());
                    }
                } else if readers.ordered() {
                    configured = readers.pins(&plan, families, pair, &python)?;
                }
            }
            ReviewPreview::Placement if readers.ordered() && self.review_override.is_none() => {
                return Err(
                    "configured reader order needs an admitted route from the worker".into(),
                );
            }
            _ => {}
        }
        if pair && self.review_override.is_some() {
            return Err("review_leg_conflicts_with_required_review_pair".into());
        }
        let pins: Vec<_> = if configured.is_empty() {
            vec![(
                self.review_override
                    .as_ref()
                    .map(|(leg, reason)| (leg.as_str(), reason.as_str())),
                (mixed && self.review_override.is_some()).then_some(""),
            )]
        } else {
            configured
                .iter()
                .map(|(leg, family)| {
                    (
                        Some((
                            leg.as_str(),
                            "native_writer_review order in spawner settings",
                        )),
                        Some(family.as_str()),
                    )
                })
                .collect()
        };
        let compound = mixed || pins.len() > 1;
        let prompt_path = self.reviews.join(if mixed {
            format!("review-{tag}-{head}.prompt.txt")
        } else {
            format!("review-{tag}.prompt.txt")
        });
        atomic_write_private(&prompt_path, prompt.as_bytes()).map_err(|error| error.to_string())?;
        let mut results = Vec::new();
        for (pin, enforce_family) in pins {
            let scoped;
            let pending = if compound || enforce_family.is_some() {
                let basis = json!([
                    pending.file_name(),
                    base,
                    head,
                    families,
                    pin,
                    enforce_family,
                    pair,
                    round,
                    prompt
                ]);
                let digest = Sha256::digest(basis.to_string().as_bytes());
                scoped = pending.with_extension(format!("{digest:x}.json"));
                scoped.as_path()
            } else {
                pending
            };
            let saved = pending.with_extension("seat.json");
            let from_saved = if compound {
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
            let recovered = match from_saved {
                Some(result) => Some(result),
                None => late_review::recover(&self.state, pending, head)?,
            };
            let mut result = match recovered {
                Some(result) => result,
                None => self.launch_native_review(
                    ReviewLaunch {
                        card,
                        head,
                        citation_base: base,
                        families,
                        pin,
                        enforce_family,
                        require_pair: pair && pin.is_none(),
                        prompt_path: &prompt_path,
                        pending,
                        max_min,
                    },
                    &command,
                )?,
            };
            if result["head"] != head {
                return Err("review comparison receipt names another commit".into());
            }
            if !matches!(
                result["verdict"].as_str(),
                Some("ACCEPT" | "REQUEST_CHANGES")
            ) {
                return Ok(result);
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
        }
        if results.len() == 1 {
            return Ok(results.remove(0));
        }
        join_comparisons(head, results, &self.reviews, tag, false)
    }
}

/// Preserve the exact comparison head in a deferral while reporting the whole writer head.
pub(super) fn overall_status(mut result: Value, head: &str) -> Value {
    result["comparison_head"] = result["head"].clone();
    result["head"] = json!(head);
    result
}

/// Combine complete commit scopes or independent configured seats into a writer verdict.
pub(super) fn join_comparisons(
    head: &str,
    results: Vec<Value>,
    reviews: &Path,
    tag: &str,
    mixed: bool,
) -> Result<Value, String> {
    let mut runs = BTreeSet::new();
    let mut families = BTreeSet::new();
    let mut receipts = Vec::new();
    for result in &results {
        if !mixed {
            let family = result["reader_family"]
                .as_str()
                .ok_or("configured seat has no verified family")?;
            if !families.insert(family) {
                return Err("configured readers served the same family".into());
            }
        }
        let ids = if let Some(scopes) = result["review_comparisons"].as_array() {
            if scopes.len() != 2 || scopes.iter().any(|scope| scope["head"] != result["head"]) {
                return Err("commit review has invalid configured seat coverage".into());
            }
            scopes
                .iter()
                .map(|scope| {
                    scope["run_id"]
                        .as_str()
                        .ok_or("review run id missing")
                        .map(str::to_owned)
                })
                .collect::<Result<Vec<_>, _>>()?
        } else if result["seat_group"].is_string() {
            review_group::run_ids(result)?
        } else {
            vec![result["run_id"]
                .as_str()
                .ok_or("review run id missing")?
                .to_owned()]
        };
        for id in ids {
            if !pg_worker_core::run::record::valid_run_id(&id) || !runs.insert(id.clone()) {
                return Err("review comparison has an invalid or duplicate run id".into());
            }
            let seat = result["seats"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(
                    result["review_comparisons"]
                        .as_array()
                        .into_iter()
                        .flatten(),
                )
                .find(|seat| seat["run_id"] == id)
                .unwrap_or(result);
            receipts.push(
                json!({"head":result["head"], "run_id":id, "leg":seat["leg"],
                "verdict":seat["verdict"], "accepted_at":seat["accepted_at"]}),
            );
        }
    }
    let primary = results
        .iter()
        .rev()
        .find(|result| result["head"] == head)
        .or_else(|| results.last())
        .ok_or("review comparisons are empty")?;
    let verdict = if results.iter().all(|row| row["verdict"] == "ACCEPT") {
        "ACCEPT"
    } else {
        "REQUEST_CHANGES"
    };
    let sections = results
        .iter()
        .map(|row| {
            format!(
                "Review comparison {} ({})\n{}",
                row["head"],
                row["leg"],
                row["text"].as_str().unwrap_or_default().trim_end()
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let text = format!("{sections}\n\nHEAD: {head}\nVERDICT: {verdict}\n");
    let path = reviews.join(format!("{tag}-comparisons.txt"));
    atomic_write_private(&path, text.as_bytes()).map_err(|error| error.to_string())?;
    Ok(
        json!({"head":head, "verdict":verdict, "status":"completed", "text":text,
        "path":path, "tested":results.iter().all(|row| row["tested"] == true),
        "run_id":primary["run_id"], "leg":primary["leg"], "host":primary["host"],
        "harness":primary["harness"], "review_comparisons":receipts}),
    )
}

#[cfg(all(test, unix))]
#[path = "native_writer_review_scope_tests.rs"]
mod tests;
