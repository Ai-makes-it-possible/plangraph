//! The one hard stop of a scheduled disk hygiene pass: what no call limit ends, this ends.
use crate::{disk_hygiene::HygieneReport, disk_runtime};
use std::{
    io::{self, Write},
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

/// Time for the notice about a hung report before the process ends.
const NOTICE: Duration = Duration::from_secs(1);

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
            std::thread::sleep(if claimed { grace } else { grace + NOTICE });
            std::process::exit(0);
        });
        if claimed {
            // The journal and stdout only: the report file keeps the last complete pass.
            let row = stop_row(started).map(|row| row.to_string());
            let written = row.and_then(|row| {
                let journal = disk_runtime::append_journal(&state, format!("{row}\n").as_bytes());
                // Nobody may read stdout any more; `println!` would end this thread there.
                let _ = writeln!(io::stdout(), "{row}");
                journal
            });
            if let Err(error) = written {
                eprintln!("ALERT disk hygiene hard stop: {error}");
            }
            std::process::exit(0);
        }
        // The report of the pass has the one row; when it hangs, the unit's log says so.
        std::thread::sleep(grace);
        eprintln!("ALERT disk hygiene hard stop: the report of the pass did not end");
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The pass has begun its report and hangs in it: the process ends and says so once.
    #[test]
    fn a_report_that_hangs_ends_with_a_notice() {
        const CHILD: &str = "PG_HYGIENE_HUNG_REPORT_CHILD";
        let name = std::thread::current().name().unwrap().to_owned();
        if let Some(state) = std::env::var_os(CHILD).map(PathBuf::from) {
            let second = Duration::from_secs(1);
            begin_report();
            watch(state, Duration::ZERO, Instant::now(), second);
            loop {
                std::thread::park();
            }
        }
        let state = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", &name, "--nocapture"])
            .env(CHILD, state.path());
        let output = crate::host_command::capture(&mut child, Duration::from_secs(40)).unwrap();
        assert!(output.status.success(), "{output:?}");
        let told = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            told.matches("ALERT disk hygiene hard stop").count(),
            1,
            "{told}"
        );
        assert!(!state.path().join("disk-hygiene.ndjson").exists());
    }

    /// Nobody reads stdout any more: the hard-stop row still reaches the journal.
    #[cfg(unix)]
    #[test]
    fn a_hard_stop_with_a_closed_stdout_reaches_the_journal() {
        const CHILD: &str = "PG_HYGIENE_CLOSED_STDOUT_CHILD";
        let name = std::thread::current().name().unwrap().to_owned();
        if let Some(state) = std::env::var_os(CHILD).map(PathBuf::from) {
            let mut ends = [0; 2];
            // SAFETY: `ends` holds the two descriptors pipe writes, and fd 1 stays open.
            unsafe {
                assert_eq!(libc::pipe(ends.as_mut_ptr()), 0);
                libc::close(ends[0]);
                assert_eq!(libc::dup2(ends[1], 1), 1);
            }
            watch(
                state,
                Duration::ZERO,
                Instant::now(),
                Duration::from_secs(1),
            );
            loop {
                std::thread::park();
            }
        }
        let state = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", &name, "--nocapture"])
            .env(CHILD, state.path());
        let output = crate::host_command::capture(&mut child, Duration::from_secs(40)).unwrap();
        assert!(output.status.success(), "{output:?}");
        let journal = std::fs::read_to_string(state.path().join("disk-hygiene.ndjson"))
            .unwrap_or_else(|error| panic!("{error}: {output:?}"));
        assert!(journal.contains("\"hard_stop\":true"), "{journal}");
    }
}
