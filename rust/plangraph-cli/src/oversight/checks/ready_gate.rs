//! Required status observations for accepted pull requests.
use super::{conflict_paths, number, sha, Status};
use crate::ci_watch::github::Github;
use serde_json::Value;
use std::path::Path;

pub(crate) use pg_worker_core::github_checks::{Gate, Required};

pub(crate) fn required_checks(gh: &mut (impl Github + ?Sized)) -> Result<Required, String> {
    pg_worker_core::github_checks::required_checks(|endpoint| gh.value(endpoint))
}

pub(crate) fn gates(
    gh: &mut (impl Github + ?Sized),
    head: &str,
    required: &Required,
) -> Result<Gate, String> {
    pg_worker_core::github_checks::gates(
        |endpoint, field| gh.pages(endpoint, field),
        head,
        required,
    )
}

/// Require a complete green observation through the same gate as the accepted-head checks.
pub(crate) fn release_gate(gh: &mut impl Github, head: &str) -> Result<bool, String> {
    let required = required_checks(gh)?;
    match gates(gh, head, &required)? {
        Gate::Green(_) => Ok(true),
        Gate::Red(name) => Err(format!("required check {name} failed")),
        Gate::Pending => Ok(false),
    }
}

/// Confirm the live PR head, then report its gate state and the latest required success time.
pub(super) fn pull_status(
    repo: &Path,
    gh: &mut impl Github,
    pr: &Value,
    head: &str,
    required: &mut Option<Required>,
) -> Result<(Status, Option<i64>), String> {
    let id = number(pr)?;
    if pr["draft"] == true {
        return Ok((Status::Draft(id), None));
    }
    let detail = gh.value(&format!("pulls/{id}"))?;
    if detail["state"] != "open" || detail["head"]["sha"] != head {
        return Ok((Status::Pending(id), None));
    }
    if detail["draft"] == true {
        return Ok((Status::Draft(id), None));
    }
    if detail["mergeable"] == false {
        let files = sha(&detail["base"]["sha"])
            .map(|base| conflict_paths(repo, base, head))
            .unwrap_or_default();
        return Ok((Status::Conflict(id, files), None));
    }
    if required.is_none() {
        *required = Some(required_checks(gh)?);
    }
    Ok(
        match gates(gh, head, required.as_ref().expect("required checks loaded"))? {
            Gate::Red(name) => (Status::Red(id, name), None),
            Gate::Green(at) if detail["mergeable"] == true => (Status::Ready(id), at),
            _ => (Status::Pending(id), None),
        },
    )
}
