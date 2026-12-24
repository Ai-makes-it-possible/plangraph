//! What the manager says about the spawner's unit, and the kind of a job queued for it.
use super::super::{limit::rest, systemctl_within};
use super::SPAWND;
use std::time::Instant;

/// What the manager says about the spawner's unit now.
pub(super) struct UnitState {
    pub(super) transient: bool,
    pub(super) pid: u32,
    pub(super) active: bool,
    pub(super) queued: Option<Job>,
    /// A job ended between the two queries, so this reading is out of date.
    pub(super) ended: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Job {
    /// The unit is being ended, by a stop or anything else that is not a start.
    Stop,
    /// A start or a restart of it.
    Start,
}

/// Ask the manager for everything recovery decides on; no query runs past `end`.
pub(super) fn unit_state(end: Instant) -> Result<UnitState, String> {
    let shown = systemctl_within(
        &[
            "show",
            SPAWND,
            "--property=Transient",
            "--property=MainPID",
            "--property=ActiveState",
            "--property=Job",
        ],
        rest(end),
    )?;
    let value = |name: &str| {
        let line = shown.lines().find_map(|line| line.strip_prefix(name));
        line.unwrap_or_default().trim()
    };
    let id = value("Job=");
    let active = value("ActiveState=");
    let (mut queued, mut ended) = (None, false);
    if id.is_empty() {
        queued = (active == "deactivating").then_some(Job::Stop);
    } else {
        let jobs = systemctl_within(&["list-jobs", "--plain", "--no-legend", SPAWND], rest(end))?;
        let kind = jobs.lines().find_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next() == Some(id)).then(|| fields.nth(1))?
        });
        match kind {
            Some("start" | "restart") => queued = Some(Job::Start),
            Some(_) => queued = Some(Job::Stop),
            None => ended = true,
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
