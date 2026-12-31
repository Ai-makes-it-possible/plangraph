//! Bind the typed acceptance to the live writer's checked scope.
use super::{Publication, Scope};
use pg_worker_core::{
    lane_delete::valid_sha,
    review_text::known_identity,
    run::{
        chain_record::{Admission, Common, Receipt, Vote},
        record::valid_run_id,
    },
};
use serde_json::Value;
use std::collections::BTreeSet;

/// Require the latest typed acceptance for the full admitted roster and checked basis.
pub(super) fn bound_vote(
    vote: Option<Receipt<Vote>>,
    admission: &Common,
    basis: &Value,
    head: &str,
) -> Result<Receipt<Vote>, String> {
    vote.filter(|vote| {
        valid_sha(head)
            && basis["head"] == head
            && vote.detail.head == head
            && vote.detail.basis == *basis
            && vote.common.state == "accepted"
            && vote.common.time >= admission.time
            && vote.common.reason.is_none()
            && vote.detail.waiting.is_empty()
            && vote.common.writer_run_id == admission.writer_run_id
            && vote.common.batch_id == admission.batch_id
            && vote.common.repository == admission.repository
            && vote.common.items == admission.items
    })
    .ok_or_else(|| {
        "ready publication requires an accepted vote for the exact run, roster and head".into()
    })
}

/// Accept only in-scope commit trailers and exact-head, accepting seat references.
pub(super) fn publication(
    scope: &Scope<'_>,
    admission: &Receipt<Admission>,
    vote: &Receipt<Vote>,
) -> Result<Publication, String> {
    let delta = scope.basis["diff_base"]
        .as_str()
        .filter(|sha| valid_sha(sha))
        .ok_or("checked review delta missing")?;
    if admission.common.state != "admitted"
        || !admission.detail.run_bound
        || admission.common.repository != scope.repo
        || admission.common.writer_run_id != scope.run
        || admission.detail.branch.strip_prefix("refs/heads/") != Some(scope.branch)
        || !scope.branch.starts_with("lane/")
        || scope.basis["base"] != admission.detail.base_commit
        || scope.basis["head"] != scope.head
        || scope.basis["already_on_main"] == true
        || !matches!(scope.basis["mode"].as_str(), Some("current" | "clean"))
        || admission.detail.base_commit == scope.head
    {
        return Err("landing admission differs from the writer's run, repository, branch or checked revision".into());
    }
    let mut lines = BTreeSet::new();
    for line in scope.trailers {
        let admitted = line.split_once(": ").is_some_and(|(trailer, key)| {
            matches!(trailer, "Plan-Item" | "Plan-Item-Part")
                && admission.common.items.iter().any(|item| item.key == key)
        });
        if !admitted {
            return Err("publication trailer is outside the admitted roster".into());
        }
        lines.insert((*line).to_owned());
    }
    if lines.is_empty() || vote.detail.seats.is_empty() {
        return Err("publication needs admitted item trailers and an accepting review seat".into());
    }
    let mut seats = BTreeSet::new();
    for seat in &vote.detail.seats {
        if !valid_run_id(&seat.run_id)
            || !known_identity(&seat.served_family)
            || !seats.insert(&seat.run_id)
            || seat.from != delta
            || seat.through != scope.head
            || seat.verdict != "ACCEPT"
            || seat.high != 0
        {
            return Err("vote differs from the completed review's exact seat scope".into());
        }
        for item in &vote.common.items {
            lines.insert(format!(
                "Review-Run: {} {} {}",
                item.key, seat.run_id, scope.head
            ));
        }
    }
    Ok(Publication {
        vote: vote.common.clone(),
        branch: scope.branch.into(),
        head: scope.head.into(),
        body: lines.into_iter().collect::<Vec<_>>().join("\n"),
    })
}
