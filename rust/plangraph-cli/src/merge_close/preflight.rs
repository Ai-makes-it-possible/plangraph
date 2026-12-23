//! Wait out a Keeper merge index refresh before the scoped close sends its apply request.
//! It only reads the refresh status, so a skipped tick changes nothing.
use super::refresh::refresh_error;
use crate::feeder::{Transport, KEEPER_TIMEOUT};
use serde_json::json;
use std::time::{Duration, Instant};

/// curl exit codes a restarting Keeper produces: no connection, an empty reply or a lost one.
const RESTART_EXITS: [&str; 4] = ["7", "52", "55", "56"];

/// Whether a failed status request can succeed once a restart is over.
fn passing(error: &str) -> bool {
    error == KEEPER_TIMEOUT
        || error
            .strip_prefix("keeper request failed: curl_exit=")
            .is_some_and(|code| RESTART_EXITS.contains(&code))
}

/// `None` when the close may run; the seconds waited when a refresh still runs at the wait.
/// Lost requests are retried with a pause. They are an error unless a refresh was seen first.
pub(super) fn wait(control: &dyn Transport, limit: Duration) -> Result<Option<u64>, String> {
    let begun = Instant::now();
    let mut pause = Duration::from_millis(250);
    let mut running = false;
    loop {
        let lost = match control.call("close_merged_auto", Some(json!({"refresh": "status"}))) {
            Ok(reply) => match reply["scan"].as_str() {
                Some("running") => {
                    running = true;
                    None
                }
                // The scoped pass scans for itself and reports its own failure.
                Some("idle" | "ready" | "failed") => return Ok(None),
                _ => return Err(refresh_error("status", &reply)),
            },
            Err(error) if passing(&error) => Some(error),
            Err(error) => return Err(error),
        };
        let remaining = limit.saturating_sub(begun.elapsed());
        if remaining.is_zero() {
            return match lost {
                Some(error) if !running => Err(error),
                _ => Ok(Some(begun.elapsed().as_secs())),
            };
        }
        std::thread::sleep(remaining.min(pause));
        pause = (pause * 2).min(Duration::from_secs(2));
    }
}
