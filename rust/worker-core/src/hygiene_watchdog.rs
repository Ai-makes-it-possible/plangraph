//! The one hard stop of a scheduled disk hygiene pass: what no call limit ends, this ends.
use crate::{disk_hygiene::HygieneReport, disk_runtime};
use std::{
    io,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        Mutex, PoisonError,
    },
    time::{Duration, Instant},
};

static STAGE: Mutex<&str> = Mutex::new("start");
static FREED: AtomicU64 = AtomicU64::new(0);
static CLAIMED: AtomicBool = AtomicBool::new(false);

/// Name the stage the pass is in.
pub fn stage(name: &'static str) {
    *STAGE.lock().unwrap_or_else(PoisonError::into_inner) = name;
}

/// Add bytes the pass has freed.
pub fn freed(bytes: u64) {
    FREED.fetch_add(bytes, SeqCst);
}

/// Take the right to write the row of this pass; only the first caller gets it.
fn claim() -> bool {
    !CLAIMED.swap(true, SeqCst)
}

/// Let the pass write its own report. When the stop has begun its row, wait here for its exit.
pub fn begin_report() {
    if !claim() {
        loop {
            std::thread::park();
        }
    }
}

/// Whether the unit manager started this process itself: a run by hand is not stopped.
pub fn started_by_unit() -> bool {
    std::env::var("SYSTEMD_EXEC_PID").is_ok_and(|pid| pid == std::process::id().to_string())
}

/// The pass's length and the stop's grace past its end; a test build can shorten both.
pub fn times(pass: Duration) -> (Duration, Duration) {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(seconds) = std::env::var("PG_HYGIENE_TEST_PASS_SECS")
        .ok()
        .and_then(|text| text.parse().ok())
    {
        return (Duration::from_secs(seconds), Duration::from_secs(2));
    }
    (pass, Duration::from_secs(30))
}

/// Start the watchdog: `grace` after `end` it writes one row and ends the process with code 0.
/// A write that hangs, its own or the pass's report, gets one more `grace`.
/// The unit's control group then ends the Git children, and the kernel releases the locks.
pub fn watch(state: PathBuf, started: Duration, end: Instant, grace: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep((end + grace).saturating_duration_since(Instant::now()));
        let claimed = claim();
        let last = std::thread::spawn(move || {
            std::thread::sleep(grace);
            std::process::exit(0);
        });
        if claimed {
            // The journal and stdout only: the report file keeps the last complete pass.
            let row = stop_row(started).map(|row| row.to_string());
            let written = row.and_then(|row| {
                println!("{row}");
                disk_runtime::append_journal(&state, format!("{row}\n").as_bytes())
            });
            if let Err(error) = written {
                eprintln!("ALERT disk hygiene hard stop: {error}");
            }
            std::process::exit(0);
        }
        let _ = last.join();
    });
}

/// The row of a stopped pass. Its freed bytes are what was counted before the stop.
fn stop_row(started: Duration) -> io::Result<serde_json::Value> {
    let mut report = HygieneReport::new(started, false);
    report.budget_exhausted = true;
    report.summary.freed_bytes = FREED.load(SeqCst);
    let mut row = report.report_json()?;
    row["ts"] = std::time::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs()
        .into();
    row["hard_stop"] = true.into();
    row["stage"] = (*STAGE.lock().unwrap_or_else(PoisonError::into_inner)).into();
    Ok(row)
}
