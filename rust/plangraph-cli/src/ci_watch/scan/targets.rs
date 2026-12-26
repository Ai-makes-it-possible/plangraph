//! Match test runs to their tracked pull requests or to main.
use serde_json::Value;
use std::collections::BTreeMap;

/// An open pull request's head commit, and what a run needs to be matched to it.
pub(super) struct Head {
    pub(super) pr: u64,
    pub(super) owner_only: bool,
    pub(super) branch: String,
    /// The repository the head branch lives in (differs from the base for a fork).
    pub(super) source: Option<String>,
}

/// The pull requests (or main) a run belongs to. A push to main is main's alone, whatever pull requests
/// share its commit. Any other run belongs to the pull requests it names (`pull_requests`); a run that
/// names none belongs to the one pull request on its commit whose head branch and head repository it ran
/// on (both repositories known and equal), and to none when that is not exactly one (two forks can share a
/// branch name and a commit).
pub(super) fn targets_of(
    run: &Value,
    sha: &str,
    event: &str,
    heads: &BTreeMap<String, Vec<Head>>,
) -> Vec<(Option<u64>, bool)> {
    if run["head_branch"] == "main" && event != "pull_request" && event != "pull_request_target" {
        return vec![(None, false)];
    }
    let on_commit: &[Head] = heads.get(sha).map_or(&[], Vec::as_slice);
    let named: Vec<u64> = run["pull_requests"]
        .as_array()
        .map(|prs| prs.iter().filter_map(|pr| pr["number"].as_u64()).collect())
        .unwrap_or_default();
    let chosen: Vec<&Head> = if !named.is_empty() {
        on_commit
            .iter()
            .filter(|head| named.contains(&head.pr))
            .collect()
    } else {
        let ran_in = run["head_repository"]["full_name"].as_str();
        let same: Vec<&Head> = on_commit
            .iter()
            .filter(|head| {
                run["head_branch"].as_str() == Some(head.branch.as_str())
                    // Both repositories must be known and equal: a run or a pull request that does not
                    // say where its branch lives cannot be matched to a branch name alone.
                    && matches!((ran_in, head.source.as_deref()), (Some(ran), Some(source)) if ran == source)
            })
            .collect();
        if same.len() == 1 {
            same
        } else {
            Vec::new()
        }
    };
    chosen
        .into_iter()
        .map(|head| (Some(head.pr), head.owner_only))
        .collect()
}
