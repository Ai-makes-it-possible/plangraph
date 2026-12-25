//! Preserve outage evidence while the worker and its run records are unavailable.
use super::{Phase, State, Store};
use crate::{host_link, run::record::valid_run_id};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeSet, io};

/// What the spawner daemon of a reachable host answered.
#[derive(Debug, PartialEq)]
pub enum Readiness {
    Ready,
    /// The named checks failed; `daemon` when none answered.
    Unavailable(Vec<String>),
    /// The serving daemon runs a replaced executable.
    Stale,
}

pub struct Observation {
    pub now: u64,
    pub ssh: bool,
    pub tailscale: Option<bool>,
    pub remote_runs: Option<BTreeSet<String>>,
    pub placed_runs: BTreeSet<String>,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Link {
    pub(super) latest_tailscale: Option<bool>,
    last_inventory_at: Option<u64>,
    last_runs: BTreeSet<String>,
    pub(super) unknown_runs: BTreeSet<String>,
    announced: Option<Announcement>,
    pub(super) maintenance_end: Option<u64>,
    sequence: u64,
    pending: Vec<Value>,
    /// The announced daemon outage, kept apart from the SSH one.
    daemon: Option<DaemonOutage>,
    /// Start of the latest recorded probe in nanoseconds: two can share one second.
    #[serde(default)]
    probe_started: u64,
}

#[derive(Deserialize, Serialize)]
struct DaemonOutage {
    stale: bool,
    since: u64,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Announcement {
    Unreachable,
    Maintenance,
    Recovered,
}

impl Announcement {
    fn rule(self) -> &'static str {
        match self {
            Self::Unreachable => "worker-host-unreachable",
            Self::Maintenance => "worker-host-maintenance",
            Self::Recovered => "worker-host-recovered",
        }
    }
}

impl Link {
    fn next_sequence(&mut self) -> io::Result<u64> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("worker alert sequence exhausted"))?;
        Ok(self.sequence)
    }

    /// Announce a daemon becoming unavailable, stale or ready again, once per change. Placement
    /// and the SSH alerts are not touched.
    fn announce_daemon(&mut self, host: &str, now: u64, readiness: Readiness) -> io::Result<()> {
        let was = self
            .daemon
            .as_ref()
            .map(|outage| (outage.stale, outage.since));
        let (rule, since, failed) = match readiness {
            Readiness::Ready => match was {
                Some((_, since)) => ("worker-host-daemon-recovered", since, Vec::new()),
                None => return Ok(()),
            },
            Readiness::Stale if was.is_some_and(|(stale, _)| stale) => return Ok(()),
            Readiness::Unavailable(_) if was.is_some_and(|(stale, _)| !stale) => return Ok(()),
            Readiness::Stale => (
                "worker-host-daemon-stale",
                was.map_or(now, |(_, since)| since),
                Vec::new(),
            ),
            Readiness::Unavailable(failed) => (
                "worker-host-daemon-unavailable",
                was.map_or(now, |(_, since)| since),
                failed,
            ),
        };
        self.daemon = (rule != "worker-host-daemon-recovered").then(|| DaemonOutage {
            stale: rule == "worker-host-daemon-stale",
            since,
        });
        let sequence = self.next_sequence()?;
        self.pending.push(json!({
            "kind":"alert", "rule":rule, "host":host, "recipient":"routing",
            "item_key":"plangraph:SPAWND-HOST-UNIT", "observed_at":now,
            "down_since":since, "sequence":sequence, "failed_checks":failed,
        }));
        Ok(())
    }
}

impl Store {
    /// Refuse placement immediately through the declared end and until a successful probe.
    pub fn set_maintenance(&self, now: u64, until: u64) -> io::Result<()> {
        let _guard = self.lock("lock")?;
        let mut state = self.load()?;
        if until <= now || i64::try_from(until).is_err() || now < state.observed_at {
            return Err(io::Error::other("maintenance end must be in the future"));
        }
        state.phase = Phase::Rejoining;
        state.maintenance_until = Some(until);
        state.link.maintenance_end = Some(until);
        self.save(&state)
    }

    /// Record one completed SSH probe that says nothing about the daemon.
    pub fn observe_liveness(&self, observed: Observation) -> io::Result<Phase> {
        let started = observed.now.saturating_mul(1_000_000_000);
        self.observe_host(observed, started, None)
    }

    /// Record one completed probe of a host in one write: its SSH result and, when the daemon
    /// sent a receipt, its readiness. `observed.now` and `started` (nanoseconds) are when the
    /// probe started; an older probe is refused. Pending alerts are stored before any of them is
    /// queued for Keeper delivery.
    pub fn observe_host(
        &self,
        observed: Observation,
        started: u64,
        daemon: Option<Readiness>,
    ) -> io::Result<Phase> {
        if observed
            .placed_runs
            .iter()
            .chain(observed.remote_runs.iter().flatten())
            .any(|id| !valid_run_id(id))
        {
            return Err(io::Error::other("invalid worker run inventory"));
        }
        let _guard = self.lock("lock")?;
        let mut state = self.load()?;
        if started < state.link.probe_started {
            return Err(io::Error::other("a later worker host probe is recorded"));
        }
        state.link.probe_started = started;
        let was_down = state.outage_since;
        state.advance(observed.now, observed.ssh)?;
        let in_maintenance = state.maintenance_until.is_some();
        let link = &mut state.link;
        link.latest_tailscale = observed.tailscale;
        if let Some(runs) = observed.remote_runs {
            link.last_runs = runs;
            link.last_inventory_at = Some(observed.now);
        }

        if !observed.ssh {
            link.unknown_runs.extend(observed.placed_runs);
            link.unknown_runs.extend(link.last_runs.iter().cloned());
        }

        let notice = if observed.ssh {
            link.announced.take().map(|_| Announcement::Recovered)
        } else if !in_maintenance || state.missed >= 2 {
            let next = if in_maintenance {
                Announcement::Maintenance
            } else {
                Announcement::Unreachable
            };
            let changed = link.announced.replace(next) != Some(next);
            changed.then_some(next)
        } else {
            None
        };

        if let Some(notice) = notice {
            let since = was_down.or(state.outage_since).expect("announced outage");
            let maintenance_end = link.maintenance_end;
            let recipient = if in_maintenance {
                "host-health"
            } else {
                "routing"
            };
            let sequence = link.next_sequence()?;
            link.pending.push(json!({
                "kind":"alert", "rule":notice.rule(), "host":self.host, "recipient":recipient,
                "item_key":"plangraph:LE-WORKER-HOSTS-UNREACHABLE-UNALERTED",
                "observed_at":observed.now, "down_since":since, "sequence":sequence,
                "unknown_run_ids":link.unknown_runs, "maintenance_until":maintenance_end,
                "tailscale_reachable":observed.tailscale, "inventory_at":link.last_inventory_at,
            }));
        }
        if observed.ssh && state.phase == Phase::Ready {
            link.unknown_runs.clear();
            link.maintenance_end = None;
        }
        if let Some(readiness) = daemon.filter(|_| !in_maintenance) {
            link.announce_daemon(&self.host, observed.now, readiness)?;
        }
        let phase = state.phase;
        // The placement hold survives an outbox write failure.
        self.save(&state)?;
        self.drain_alerts(&mut state)?;
        Ok(phase)
    }

    fn drain_alerts(&self, state: &mut State) -> io::Result<()> {
        if state.link.pending.is_empty() {
            return Ok(());
        }
        for event in &state.link.pending {
            host_link::enqueue_worker_alert(&self.root, event)?;
        }
        state.link.pending.clear();
        self.save(state)
    }
}
