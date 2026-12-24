//! Binds one daemon run to a durable slot of `<state>/slots.json` before its launcher call.
//!
//! The local supervisor gate stays the one admission queue; this seam mirrors it into the
//! shared slot table so a restart (and every other reader of the table) sees what the daemon
//! holds:
//!
//! - **pending**: the run waits in the local queue; a [`Ticket`] owned by this daemon's
//!   `(pid, start_time)` is in `queued`. Nothing is launched.
//! - **bound**: the run was admitted; its ticket became an [`ActiveSlot`] with `bound = true`,
//!   still owned by the daemon identity and naming the confinement unit it is about to create.
//!   [`SlotBind::reserve`] must succeed before the launcher is called; a refusal ends the run
//!   without a launcher call.
//! - **launched**: [`SlotBind::launched`] re-keys the row to the process identity of the run,
//!   the key the restart reconciliation matches a run record against.
//!
//! The monitor persists `launch_started` in the run record before it calls the launcher; the
//! launcher may spawn before a scope exists (and a plain launch never has one), so from that
//! point the outcome of a crash is unknown and the row stays held. A daemon that dies after the
//! bind but before that marker left a row with no process behind it. [`release_pre_exec`] frees
//! such a row only on proof (dead owner, a run record with neither a process nor the marker,
//! and a [`StartProof`] that no scope exists); a live owner, a launch that began or an answer of
//! "unknown" keeps it.
use super::group::unit_name;

mod restart;
use crate::{
    hosts::Role,
    slots::{self, ActiveSlot, HolderLock, SlotClass, SlotError, SlotTable, Ticket},
};
pub use restart::{release_pre_exec, StartProof, Started};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

const LOCK_WAIT: Duration = Duration::from_secs(2);
/// Record field the monitor sets, durably, right before the launcher call.
pub const LAUNCH_STARTED: &str = "launch_started";
/// Record field naming the daemon that created a queued record.
pub const SLOT_OWNER: &str = "slot_owner";
/// File in the run directory that claims the run id for one daemon.
const CLAIM_FILE: &str = "claim";

/// The daemon's own identity and the slot every run it starts asks for.
#[derive(Debug, Clone)]
pub struct SlotBindCfg {
    /// Directory holding `slots.json`.
    pub slots_dir: PathBuf,
    pub daemon_pid: u32,
    /// Opaque start time of the daemon process (see [`ActiveSlot::start_time`]).
    pub daemon_start_time: u64,
    pub role: Role,
    pub class: SlotClass,
    pub repo_id: String,
    pub reservation_mb: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum BindError {
    #[error("slot table: {0}")]
    Table(#[from] SlotError),
    #[error("run id already holds a slot")]
    Held,
    #[error("run id already has a run directory")]
    Exists,
    #[error("run directory: {0}")]
    Dir(String),
}

pub(super) struct SlotBind {
    cfg: SlotBindCfg,
    /// The `(pid, start_time)` each bound run's row is currently keyed by.
    keys: Mutex<HashMap<String, (u32, u64)>>,
    /// Ids whose rows the next saved write takes off the table: the queued ticket of a withdrawn
    /// run, and the bound row under the given key where freeing a reservation failed.
    stale: Mutex<HashMap<String, Option<(u32, u64)>>>,
    /// The ticket file this daemon keeps locked for each run it has claimed to start.
    holders: Mutex<HashMap<String, HolderLock>>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl SlotBind {
    pub(super) fn new(cfg: SlotBindCfg) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            keys: Mutex::new(HashMap::new()),
            stale: Mutex::new(HashMap::new()),
            holders: Mutex::new(HashMap::new()),
        })
    }
    fn owner(&self) -> (u32, u64) {
        (self.cfg.daemon_pid, self.cfg.daemon_start_time)
    }
    /// The `{pid, start_time}` the queued record carries, so recovery can tell a start this
    /// daemon abandoned (and prove it dead) from every other queued record.
    pub(super) fn owner_value(&self) -> serde_json::Value {
        let (pid, start_time) = self.owner();
        serde_json::json!({"pid": pid, "start_time": start_time})
    }
    /// Claim `run_id` exclusively before anything of the run is prepared. The claim is a
    /// `claim` file created with `create_new` in the run directory (the daemon already writes
    /// its prompt there, so the directory itself is not the token). A run that already has a
    /// record, or a claim of another owner, is refused and nothing of it is touched; the
    /// claimant's own earlier claim is re-entered, so the daemon claims at the head of its
    /// start and the supervisor claims again when the start reaches it. No slot of another
    /// owner may hold the id. Read-only on the slot table.
    pub(super) fn claim_run(&self, run_id: &str) -> Result<(), BindError> {
        let dir = super::record::run_dir(&self.cfg.slots_dir, run_id)
            .map_err(|e| BindError::Dir(e.to_string()))?;
        let dir_error = |e: std::io::Error| BindError::Dir(e.to_string());
        std::fs::create_dir_all(&dir).map_err(dir_error)?;
        // A withdrawal of this id that is not saved yet is finished first: saved later, it
        // would take the claim of this start away and let another owner claim the id.
        {
            let mut stale = self.stale.lock().unwrap();
            if stale.contains_key(run_id) {
                self.write_table(&mut stale, |_| ())?;
            }
        }
        if dir.join("record.json").exists() {
            return Err(BindError::Exists);
        }
        let owner = self.owner_value().to_string();
        let claim = dir.join(CLAIM_FILE);
        let created = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&claim)
        {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(owner.as_bytes()).map_err(dir_error)?;
                true
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // Only this daemon's own earlier claim may be re-entered.
                if std::fs::read_to_string(&claim).ok().as_deref() != Some(owner.as_str()) {
                    return Err(BindError::Exists);
                }
                false
            }
            Err(e) => return Err(dir_error(e)),
        };
        let (pid, start) = self.owner();
        let held = slots::with_table(&self.cfg.slots_dir, LOCK_WAIT, |table| {
            table.active.iter().any(|s| s.run_id == run_id)
                || table
                    .queued
                    .iter()
                    .any(|t| t.run_id == run_id && (t.pid, t.start_time) != (pid, start))
        });
        match held {
            Ok(false) => Ok(()),
            other => {
                if created {
                    let _ = std::fs::remove_file(&claim);
                }
                other?;
                Err(BindError::Held)
            }
        }
    }
    /// Keep the ticket file of `run_id` locked from before its first row until the table that no
    /// longer has its row is saved. [`SlotBind::launched`] leaves the file as it is.
    pub(super) fn hold(&self, run_id: &str) -> Result<(), BindError> {
        let mut holders = self.holders.lock().unwrap();
        if !holders.contains_key(run_id) {
            let dir = &self.cfg.slots_dir;
            // One locked file serves the runs of this owner, so a full queue costs one
            // descriptor.
            let shared = holders.values().next();
            let lock = match shared.and_then(|held| held.share(dir, run_id).ok()) {
                Some(lock) => lock,
                None => {
                    let (pid, start) = self.owner();
                    slots::hold_ticket(dir, run_id, pid, start)
                        .map_err(|e| BindError::Dir(e.to_string()))?
                }
            };
            holders.insert(run_id.into(), lock);
        }
        Ok(())
    }
    fn let_go(&self, run_id: &str) {
        if let Some(lock) = self.holders.lock().unwrap().remove(run_id) {
            lock.release();
        }
    }
    /// Persist the pending entry of a run that waits in the local queue, under the role of the
    /// run (the role of the run record, which restart reconciliation compares).
    pub(super) fn pending(&self, run_id: &str, role: Option<Role>) -> Result<(), BindError> {
        let ticket = Ticket {
            run_id: run_id.into(),
            pid: self.cfg.daemon_pid,
            start_time: self.cfg.daemon_start_time,
            enqueued_ms: now_ms(),
            role: role.unwrap_or(self.cfg.role),
            class: self.cfg.class,
            repo_id: self.cfg.repo_id.clone(),
            reservation_mb: self.cfg.reservation_mb,
        };
        let mut stale = self.stale.lock().unwrap();
        self.write_table(&mut stale, |table| {
            if table.active.iter().any(|s| s.run_id == run_id) {
                return Err(BindError::Held);
            }
            if !table.queued.iter().any(|t| t.run_id == run_id) {
                table.queued.push(ticket);
            }
            Ok(())
        })?
    }
    /// Drop the pending entry of a run that left the queue without a bind.
    pub(super) fn withdraw(&self, run_id: &str) {
        let mut stale = self.stale.lock().unwrap();
        stale.entry(run_id.into()).or_insert(None);
        if let Err(error) = self.write_table(&mut stale, |_| ()) {
            eprintln!("slot ticket cleanup deferred for {run_id}: {error}");
        }
    }
    fn write_table<R>(
        &self,
        stale: &mut HashMap<String, Option<(u32, u64)>>,
        change: impl FnOnce(&mut SlotTable) -> R,
    ) -> Result<R, SlotError> {
        let (pid, start) = self.owner();
        let result = slots::with_table(&self.cfg.slots_dir, LOCK_WAIT, |table| {
            table.queued.retain(|ticket| {
                (ticket.pid, ticket.start_time) != (pid, start)
                    || !stale.contains_key(&ticket.run_id)
            });
            for (run_id, row) in stale.iter() {
                if let Some((pid, start)) = *row {
                    slots::release(table, run_id, pid, start);
                }
            }
            change(table)
        })?;
        // The table only becomes durable after the closure returns.
        let owner = self.owner_value().to_string();
        let mut freed = false;
        for (run_id, row) in stale.drain() {
            freed |= row.is_some();
            // The row is off the saved table. Release its ticket while the claim still keeps
            // other owners off this id and its ticket file.
            self.let_go(&run_id);
            if let Ok(dir) = super::record::run_dir(&self.cfg.slots_dir, &run_id) {
                let claim = dir.join(CLAIM_FILE);
                let ours = std::fs::read_to_string(&claim).ok().as_deref() == Some(owner.as_str());
                if ours && !dir.join("record.json").exists() {
                    let _ = std::fs::remove_file(claim);
                }
            }
        }
        if freed {
            let _ = slots::touch_wake(&self.cfg.slots_dir);
        }
        Ok(result)
    }
    /// Turn the pending entry into the bound reservation. Refused when another owner holds a
    /// slot of this run id or the table cannot be written: the caller must not launch.
    pub(super) fn reserve(self: &Arc<Self>, run_id: &str) -> Result<Reservation, BindError> {
        let (pid, start) = self.owner();
        let created_ms = now_ms();
        let mut stale = self.stale.lock().unwrap();
        self.write_table(&mut stale, |table| {
            if table.active.iter().any(|s| s.run_id == run_id) {
                return Err(BindError::Held);
            }
            let own = |t: &Ticket| t.run_id == run_id && t.pid == pid && t.start_time == start;
            let ticket = table.queued.iter().find(|t| own(t)).cloned();
            table.queued.retain(|t| !own(t));
            table.active.push(ActiveSlot {
                run_id: run_id.into(),
                pid,
                start_time: start,
                role: ticket.as_ref().map_or(self.cfg.role, |t| t.role),
                class: self.cfg.class,
                repo_id: self.cfg.repo_id.clone(),
                seat_slot: None,
                group: Some(unit_name(run_id)),
                reservation_mb: ticket.map_or(self.cfg.reservation_mb, |t| t.reservation_mb),
                created_ms,
                bound: true,
            });
            Ok(())
        })??;
        self.keys
            .lock()
            .unwrap()
            .insert(run_id.into(), (pid, start));
        Ok(Reservation {
            bind: self.clone(),
            run_id: run_id.into(),
        })
    }
    /// Re-key the row of `run_id` to the process the launcher started.
    pub(super) fn launched(&self, run_id: &str, pid: u32, start_time: u64, group: Option<&str>) {
        let Some(old) = self.keys.lock().unwrap().get(run_id).copied() else {
            return;
        };
        let mut stale = self.stale.lock().unwrap();
        let changed = self.write_table(&mut stale, |table| {
            let row = table
                .active
                .iter_mut()
                .find(|s| s.run_id == run_id && (s.pid, s.start_time) == old);
            row.is_some_and(|row| {
                row.pid = pid;
                row.start_time = start_time;
                row.group = group.map(Into::into);
                true
            })
        });
        if changed.unwrap_or(false) {
            self.keys
                .lock()
                .unwrap()
                .insert(run_id.into(), (pid, start_time));
        }
    }
}

/// The bound row of one run; dropping it frees the slot and wakes the waiters.
pub(super) struct Reservation {
    bind: Arc<SlotBind>,
    run_id: String,
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let key = self.bind.keys.lock().unwrap().remove(&self.run_id);
        let Some((pid, start)) = key else { return };
        let mut stale = self.bind.stale.lock().unwrap();
        let freed = self.bind.write_table(&mut stale, |table| {
            slots::release(table, &self.run_id, pid, start)
        });
        // A row that could not be taken off the table keeps its ticket held until a later write
        // takes it off.
        let Ok(freed) = freed else {
            stale.insert(self.run_id.clone(), Some((pid, start)));
            return;
        };
        if freed {
            let _ = slots::touch_wake(&self.bind.cfg.slots_dir);
        }
        self.bind.let_go(&self.run_id);
    }
}
