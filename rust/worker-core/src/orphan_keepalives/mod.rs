//! Select stale Windows shell keepalives and report each stop outcome.
use crate::run::record_io::{append_private, atomic_write_private};
use serde::Serialize;
use std::{io, path::Path};

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows;
#[cfg(all(windows, target_arch = "x86_64"))]
pub use windows::{checkout_in_use, process_parent};

const MIN_AGE_SECONDS: u64 = 12 * 60 * 60;
const JOURNAL_NAME: &str = "orphan-keepalives.ndjson";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Shape {
    Tail,
    Sleep,
}

impl Shape {
    /// Render only the known command, without paths or arbitrary process arguments.
    fn command(self) -> &'static str {
        match self {
            Self::Tail => "tail -f /dev/null",
            Self::Sleep => "sleep infinity",
        }
    }

    /// Recognize the two candidate executable names.
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn image(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "tail.exe" | "tail" => Some(Self::Tail),
            "sleep.exe" | "sleep" => Some(Self::Sleep),
            _ => None,
        }
    }

    /// Require an exact argument list for the image shape.
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::Tail => &["-f", "/dev/null"],
            Self::Sleep => &["infinity"],
        }
    }
}

#[derive(Clone, Copy)]
struct Process {
    pid: u32,
    age_seconds: u64,
    shape: Shape,
    resident_bytes: u64,
    cpu_ticks: u64,
    parent_gone: bool,
    unprotected: bool,
}

#[derive(Serialize)]
struct Row {
    pub(super) pid: u32,
    pub(super) age_seconds: u64,
    pub(super) command: &'static str,
    pub(super) stopped: bool,
}

#[derive(Default, Serialize)]
struct Report {
    pub(super) stale: usize,
    pub(super) resident_bytes: u64,
    pub(super) rows: Vec<Row>,
}

impl Report {
    /// Publish the latest report and retain each scheduled sample, including zero counts.
    fn publish(
        &self,
        directory: &Path,
        observed_at: chrono::DateTime<chrono::Utc>,
        scheduled: bool,
    ) -> io::Result<()> {
        atomic_write_private(
            &directory.join("orphan-keepalives.json"),
            &serde_json::to_vec(self)?,
        )?;
        if scheduled {
            let mut sample = serde_json::to_vec(&serde_json::json!({
                "event": "sample",
                "time": observed_at.to_rfc3339(),
                "stale": self.stale,
                "resident_bytes": self.resident_bytes,
                "stopped": self.rows.iter().filter(|row| row.stopped).count(),
            }))?;
            sample.push(b'\n');
            append_private(&directory.join(JOURNAL_NAME), &sample)?;
        }
        Ok(())
    }
}

/// Select only old, idle, unprotected orphans and record each stop outcome.
fn sweep(
    processes: impl IntoIterator<Item = Process>,
    mut stop: impl FnMut(Process) -> bool,
) -> Report {
    let mut report = Report::default();
    for process in processes.into_iter().filter(|row| {
        row.parent_gone
            && row.unprotected
            && row.age_seconds >= MIN_AGE_SECONDS
            && row.cpu_ticks == 0
    }) {
        report.stale += 1;
        report.resident_bytes = report.resident_bytes.saturating_add(process.resident_bytes);
        report.rows.push(Row {
            pid: process.pid,
            age_seconds: process.age_seconds,
            command: process.shape.command(),
            stopped: stop(process),
        });
    }
    report
}

/// Run one Windows stall-watchdog keepalive check. A manual run defaults to reporting.
#[cfg(all(windows, target_arch = "x86_64"))]
pub fn cli(args: &[String]) -> i32 {
    let apply = match args {
        [] => false,
        [arg] if arg == "--apply" => true,
        _ => {
            eprintln!("usage: plangraph orphan-keepalives [--apply]");
            return 2;
        }
    };
    match windows::run(apply).and_then(|report| Ok(serde_json::to_string(&report)?)) {
        Ok(report) => {
            println!("{report}");
            0
        }
        Err(error) => {
            eprintln!("orphan keepalive check: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests;
