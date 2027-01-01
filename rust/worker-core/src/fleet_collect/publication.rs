//! Publish the shared placement request after the fleet histories have settled.
use crate::{
    admission::{
        reading_age,
        shadow::{readiness_age, write_writer_checked},
        Demand, HostReading,
    },
    hosts::HostEntry,
};
use serde_json::{json, Value};
use std::{cell::Cell, io, path::Path, time::Duration};

/// One host's result and the history outcome recorded alongside it in the journal.
pub(super) struct CollectedHost<'a> {
    pub host: &'a HostEntry,
    pub reading: HostReading,
    pub checked_at: Option<Duration>,
    pub runs: Option<u64>,
    pub ready: Option<u64>,
    pub history_error: Option<String>,
}

impl CollectedHost<'_> {
    /// Keep the existing readiness window and refuse fractional time beyond its boundary.
    fn readiness_age(&self, now: Duration) -> Result<(), String> {
        let Some(checked_at) = self.checked_at else {
            return Ok(());
        };
        readiness_age(now, checked_at)
    }

    /// A collected reading may serve placement only while it is within the shared age limit.
    fn snapshot_age(&self, now: Duration) -> Result<(), String> {
        if self.reading.observation_error.is_some() {
            return Ok(());
        }
        reading_age(now.as_secs(), self.reading.ts)
    }

    /// Replace a reading that expired during staging by the same shape an old snapshot gets at
    /// collection: no measurements, no capabilities, and the age as the observation error.
    fn refuse_old_snapshot(&mut self, now: Duration) {
        if let Err(reason) = self.snapshot_age(now) {
            self.checked_at = None;
            self.reading = HostReading {
                reachable: true,
                observation_error: Some(reason),
                ..super::empty_reading(self.host, self.reading.ts)
            };
        }
    }

    /// Keep physical observations while withholding disk and capabilities on a refusal.
    fn refuse_expired(&mut self, now: Duration) {
        self.refuse_old_snapshot(now);
        if let Err(reason) = self.readiness_age(now) {
            self.checked_at = None;
            self.reading.capabilities = None;
            self.reading.state_disk_free_bytes = None;
            self.reading.work_free_bytes = None;
            self.reading.cargo_free_bytes = None;
            self.reading.readiness_refusal = Some(reason);
        }
    }

    /// Keep the compatible seconds field and attach the sweep's original fractional part.
    fn wire_reading(&self) -> serde_json::Result<Value> {
        let mut row = serde_json::to_value(&self.reading)?;
        if let Some(at) = self.checked_at {
            row["capabilities"]["checked_at_subsec_nanos"] = json!(at.subsec_nanos());
        }
        Ok(row)
    }

    /// Report the final placement projection and history outcome.
    fn log(&self, now: Duration) {
        let reading = &self.reading;
        println!(
            "{}",
            json!({
                "host": reading.host, "at": now.as_secs(), "reading_at": reading.ts,
                "readiness_at": reading.capabilities.as_ref().map(|ready| ready.checked_at),
                "readiness_at_subsec_nanos": self.checked_at.map(|at| at.subsec_nanos()),
                "readiness_refusal": reading.readiness_refusal,
                "running_writers": reading.running_writers,
                "writer_occupancy_refusal": reading.writer_occupancy_refusal,
                "runs": self.runs, "ready": self.ready,
                "collected": reading.observation_error.is_none(),
                "reason": reading.observation_error, "history_error": self.history_error
            })
        );
    }
}

/// Drop evidence that expires during staging and retry with the remaining valid readings.
pub(super) fn write(
    state: &Path,
    clock: &impl Fn() -> Duration,
    demand: Demand,
    hosts: &mut [CollectedHost<'_>],
) -> io::Result<()> {
    let mut now = clock();
    loop {
        hosts.iter_mut().for_each(|host| host.refuse_expired(now));
        let rows = hosts
            .iter()
            .map(CollectedHost::wire_reading)
            .collect::<Result<Vec<_>, _>>()?;
        let expired_at = Cell::new(None);
        let result = write_writer_checked(state, now.as_secs(), demand, &rows, &|| {
            let at = clock();
            if hosts
                .iter()
                .any(|host| host.readiness_age(at).is_err() || host.snapshot_age(at).is_err())
            {
                expired_at.set(Some(at));
                return Err(io::Error::other("evidence expired before publication"));
            }
            Ok(())
        });
        if let Some(at) = expired_at.get() {
            now = at;
        } else {
            hosts.iter().for_each(|host| host.log(now));
            return result;
        }
    }
}
