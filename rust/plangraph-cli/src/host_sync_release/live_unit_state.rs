//! What the manager says about the spawner's unit, and the kind of a job queued for it.
use super::super::{rest, systemctl_within};
use super::SPAWND;
use std::time::Instant;

/// What the manager says about the spawner's unit now.
pub(super) struct UnitState {
    pub(super) transient: bool,
    pub(super) pid: u32,
    pub(super) active: bool,
    pub(super) queued: Option<Job>,
    /// A job that ended between the two queries of this reading.
    pub(super) ended: Option<Job>,
}

#[derive(Clone, Copy)]
pub(super) enum Job {
    /// The unit is being ended, by a stop or anything else that is not a start.
    Stop,
    /// A start or a restart of it.
    Start,
}

/// Ask the manager for everything recovery decides on, within the wait's limit.
pub(super) fn unit_state(deadline: Instant) -> Result<UnitState, String> {
    let shown = systemctl_within(
        &[
            "show",
            SPAWND,
            "--property=Transient",
            "--property=MainPID",
            "--property=ActiveState",
            "--property=Job",
        ],
        rest(deadline),
    )?;
    let value = |name: &str| {
        let line = shown.lines().find_map(|line| line.strip_prefix(name));
        line.unwrap_or_default().trim()
    };
    let id = value("Job=");
    let active = value("ActiveState=");
    let (mut queued, mut ended) = (None, None);
    if id.is_empty() {
        queued = (active == "deactivating").then_some(Job::Stop);
    } else {
        let jobs = systemctl_within(
            &["list-jobs", "--plain", "--no-legend", SPAWND],
            rest(deadline),
        )?;
        let kind = jobs.lines().find_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next() == Some(id)).then(|| fields.nth(1))?
        });
        match kind {
            Some("start" | "restart") => queued = Some(Job::Start),
            Some(_) => queued = Some(Job::Stop),
            // It ended since it was shown: the unit as shown tells what it was.
            None if matches!(active, "active" | "deactivating" | "reloading") => {
                ended = Some(Job::Stop);
            }
            None => ended = Some(Job::Start),
        }
    }
    Ok(UnitState {
        transient: value("Transient=") == "yes",
        pid: value("MainPID=").parse().unwrap_or(0),
        active: active == "active",
        queued,
        ended,
    })
}
