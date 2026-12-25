//! `pass wait`: one wait per role, to the next full step of the clock or until it is urgent.

use super::folder::{self, Folder};
use crate::atomic;
use chrono::Utc;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

pub const STEP_MINUTES: u64 = 30;
const POLL: Duration = Duration::from_secs(5);

/// The end of a wait that starts at `now`, both in seconds: the next full step of the clock,
/// and one step more when the rest is shorter than half a step.
pub fn next_end(now: u64, step: u64) -> u64 {
    let rest = step - now % step;
    now + if rest * 2 < step { rest + step } else { rest }
}

/// Sleep until `end`, or until something is urgent; it looks every 5 seconds.
fn hold(
    end: u64,
    urgent: impl Fn() -> bool,
    now: impl Fn() -> u64,
    mut sleep: impl FnMut(Duration),
) {
    while !urgent() {
        let left = end.saturating_sub(now());
        if left == 0 {
            return;
        }
        sleep(POLL.min(Duration::from_secs(left)));
    }
}

/// A regular file under this very name. A link is none: taking it would leave a name that no read opens.
fn own_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_file())
}

/// Wait, then print what is urgent and the events since the seen mark, and move the mark.
pub fn wait(folder: &Folder, role: &str, minutes: u64) -> Result<(), String> {
    let failed = |what: &str, error: std::io::Error| format!("{what}: {error}");
    folder.create().map_err(|e| failed("the pass folder", e))?;
    let lock = folder::open(
        File::options().create(true).write(true).truncate(false),
        &folder.file(role, "lock"),
    )
    .map_err(|e| failed("the lock of the role", e))?;
    lock.try_lock()
        .map_err(|_| format!("a wait for {role} runs already"))?;
    let now = || Utc::now().timestamp().max(0) as u64;
    let urgent = folder.file(role, "urgent");
    // What a stopped wait had taken and not yet said to the end.
    let taken = folder.file(role, "urgent.taken");
    let end = next_end(now(), minutes * 60);
    let due = || own_file(&urgent) || own_file(&taken);
    hold(end, due, now, std::thread::sleep);

    let mut out = std::io::stdout().lock();
    let said = |error: std::io::Error| failed("cannot print the pass", error);
    let held = {
        let _lock = atomic::lock_for(&urgent, Duration::from_secs(10))
            .map_err(|e| failed("the urgent file", e))?;
        // A newer urgent file stays for the next wait.
        own_file(&taken) || (own_file(&urgent) && fs::rename(&urgent, &taken).is_ok())
    };
    if held {
        let text = folder::read(&taken).map_err(|e| failed("the urgent file", e))?;
        for line in String::from_utf8_lossy(&text).lines() {
            writeln!(out, "URGENT: {line}").map_err(said)?;
        }
    }
    let events =
        folder::lines(&folder.file(role, "events")).map_err(|e| failed("the events", e))?;
    // A file with fewer lines than were seen is a new one.
    let seen = Some(folder.seen(role)).filter(|seen| *seen <= events.len());
    let new = &events[seen.unwrap_or(0)..];
    let at = folder::clock(Utc::now());
    writeln!(out, "pass {at} UTC, {} events", new.len()).map_err(said)?;
    for line in new {
        writeln!(out, "{line}").map_err(said)?;
    }
    out.flush().map_err(said)?;
    atomic::write(
        &folder.file(role, "seen"),
        format!("{}\n", events.len()).as_bytes(),
    )
    .map_err(|e| failed("the seen mark", e))?;
    if held {
        let _ = fs::remove_file(taken);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{hold, next_end};
    use std::cell::Cell;

    #[test]
    fn a_wait_ends_at_the_next_full_step_and_a_short_rest_adds_one() {
        assert_eq!(next_end(0, 1800), 1800);
        assert_eq!(next_end(900, 1800), 1800);
        assert_eq!(next_end(901, 1800), 3600);
        assert_eq!(next_end(1799, 1800), 3600);
        assert_eq!(next_end(5400 + 10, 1800), 7200);
    }

    #[test]
    fn a_wait_sleeps_to_its_end_in_short_steps_and_ends_at_once_when_urgent() {
        let clock = Cell::new(100);
        let slept = Cell::new(0);
        let sleep = |time: std::time::Duration| {
            assert!(time.as_secs() <= 5);
            slept.set(slept.get() + 1);
            clock.set(clock.get() + time.as_secs());
        };
        hold(112, || false, || clock.get(), sleep);
        assert_eq!((clock.get(), slept.get()), (112, 3));
        hold(1000, || clock.get() >= 122, || clock.get(), sleep);
        assert_eq!(clock.get(), 122);
    }
}
