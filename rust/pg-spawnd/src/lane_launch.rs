//! The admission of one writer launch: a check of its keys against the live runs of the one
//! state path the entry point resolved. Nothing is reserved.

use crate::lane_branches::WithBranches;
use crate::lane_guard::{admit, check_keys, Observed, Refusal};
use std::{path::Path, time::Instant};

/// The refusal used when a native admission exhausted its single work budget.
pub const ADMISSION_TIMEOUT: &str = "writer admission timed out";

/// The run-local fence written before rolling back a failed native start.
pub const START_FENCE: &str = "failed-start.json";

/// Read the fence before trusting a startup projection that can lag rollback.
pub fn start_failure(path: &Path) -> Result<Option<String>, String> {
    use crate::record_file::{read_json, ReadError};
    match read_json(&path.with_file_name(START_FENCE)) {
        Ok(value) => value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "invalid failed start fence".into())
            .map(Some),
        Err(ReadError::Missing) => Ok(None),
        Err(ReadError::Invalid) => Err("invalid failed start fence".into()),
    }
}

/// One writer launch to admit.
pub struct LaunchRequest<'a> {
    pub prompt: &'a str,
    /// Keys the launch card names besides the brief's own.
    pub extra: &'a [String],
    /// The one state path of the entry point.
    pub state: &'a Path,
}

/// Check the keys of the prompt (typed batch members, or the statements of a plain brief) and of
/// the card against the live runs of `state`. Returns the admitted keys, to be written into the
/// card that registers the run.
pub fn admit_launch(request: &LaunchRequest) -> Result<Vec<String>, Refusal> {
    admit(
        request.prompt,
        request.extra,
        &Observed {
            state: request.state.to_owned(),
        },
    )
}

/// Check a native or fleet writer's keys against host runs, the unmerged remote branches of
/// `repo` (but for the one `push_ref` names) and Keeper. Only Keeper's refusal can be
/// overridden. Return the reason to be saved if the override was used.
pub fn check_writer_lanes(
    state: &Path,
    repo: Option<&Path>,
    push_ref: Option<&str>,
    keys: &[String],
    reason: Option<&str>,
    keeper: impl FnOnce(&[String], Option<&Path>, Option<&str>) -> Result<bool, Refusal>,
) -> Result<Option<String>, Refusal> {
    check_writer_lanes_before(state, repo, push_ref, keys, reason, None, keeper)
}

/// Check the writer's lanes using the caller's absolute deadline for Git and Keeper reads.
pub fn check_writer_lanes_before(
    state: &Path,
    repo: Option<&Path>,
    push_ref: Option<&str>,
    keys: &[String],
    reason: Option<&str>,
    deadline: Option<Instant>,
    keeper: impl FnOnce(&[String], Option<&Path>, Option<&str>) -> Result<bool, Refusal>,
) -> Result<Option<String>, Refusal> {
    let reason = reason.map(str::trim);
    if reason.is_some_and(|reason| reason.is_empty() || reason.chars().any(char::is_control)) {
        return Err(Refusal {
            code: "batch_input",
            message: "lane override requires a nonblank single-line reason".into(),
        });
    }
    let runs = Observed {
        state: state.to_owned(),
    };
    let local = check_keys(
        keys,
        &WithBranches {
            runs: &runs,
            repo,
            push_ref,
            deadline,
        },
    );
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(Refusal {
            code: "writer_admission_timeout",
            message: ADMISSION_TIMEOUT.into(),
        });
    }
    local?;
    let overridden = keeper(keys, repo, reason)?;
    Ok(reason.filter(|_| overridden).map(str::to_owned))
}
