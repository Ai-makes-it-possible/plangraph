//! Wait out a Keeper merge index refresh or restart before a scheduled job goes on.
//! It only reads, so a skipped tick changes nothing.
use super::refresh::refresh_error;
use crate::deploy_manifest::{
    systemd::{show_command, Properties, Systemctl},
    Scope,
};
use crate::feeder::KEEPER_TIMEOUT;
use pg_worker_core::host_command::capture_with_environment;
use serde_json::Value;
use std::time::{Duration, Instant};

/// curl exit codes a restarting Keeper produces: no connection, an empty reply or a lost one.
const RESTART_EXITS: [&str; 4] = ["7", "52", "55", "56"];
const KEEPER_UNIT: &str = "plangraph-keeper.service";
/// The longest one status request may take.
const STATUS_SECONDS: u32 = 10;
/// The longest the user manager may take to answer one probe.
const PROBE: Duration = Duration::from_secs(2);

/// The user manager, asked under a time limit so that a stalled one cannot hold the job.
pub(super) struct Manager;

impl Systemctl for Manager {
    fn show(&self, scope: Scope, unit: &str) -> Result<String, String> {
        let output = capture_with_environment(&mut show_command(scope, unit), PROBE)
            .map_err(|error| format!("systemctl show {unit}: {error}"))?;
        if !output.status.success() {
            return Err(format!("systemctl show {unit}: {}", output.status));
        }
        String::from_utf8(output.stdout).map_err(|error| format!("systemctl show {unit}: {error}"))
    }
}

/// Whether a failed status request can succeed once a restart is over.
pub(super) fn passing(error: &str) -> bool {
    error == KEEPER_TIMEOUT
        || error
            .strip_prefix("keeper request failed: curl_exit=")
            .is_some_and(|code| RESTART_EXITS.contains(&code))
}

/// Whether the Keeper's service was started again since this invocation began.
pub(super) struct Restart<'a> {
    manager: &'a dyn Systemctl,
    before: Option<String>,
}

impl<'a> Restart<'a> {
    pub(super) fn watch(manager: &'a dyn Systemctl) -> Self {
        Self {
            manager,
            before: invocation(manager),
        }
    }

    /// Two different valid invocations attest a restart; anything less attests nothing.
    pub(super) fn seen(&self) -> bool {
        match (&self.before, invocation(self.manager)) {
            (Some(before), Some(now)) => *before != now,
            _ => false,
        }
    }
}

/// The running invocation of the Keeper's loaded user unit.
fn invocation(manager: &dyn Systemctl) -> Option<String> {
    let text = manager.show(Scope::User, KEEPER_UNIT).ok()?;
    let unit = Properties::parse(&text);
    let id = unit.get("InvocationID")?;
    (unit.get("LoadState") == Some("loaded")
        && id.len() == 32
        && id.bytes().all(|byte| byte.is_ascii_hexdigit())
        && id.bytes().any(|byte| byte != b'0'))
    .then(|| id.to_owned())
}

/// What the wait found.
pub(super) enum Waited {
    /// The close may run. `typed` says whether this Keeper reports generations, and so reads the
    /// scheduled marker and answers a refresh that began meanwhile as pending.
    Go { typed: bool },
    /// A refresh or a restart was seen and had not ended after these seconds.
    Pending(u64),
}

/// Ask for the refresh status until the close may run or the wait ends. `status` sends one request
/// with the given time limit in seconds. Lost requests are retried with a pause; they are an error
/// unless a refresh or a restart was seen. A zero wait observes once.
pub(super) fn wait(
    status: &dyn Fn(u32) -> Result<Value, String>,
    manager: &dyn Systemctl,
    limit: Duration,
) -> Result<Waited, String> {
    // The probes count against the wait too.
    let begun = Instant::now();
    let restart = Restart::watch(manager);
    let mut pause = Duration::from_millis(250);
    let mut refreshing = false;
    loop {
        let seconds = if limit.is_zero() {
            STATUS_SECONDS
        } else {
            let left = limit.saturating_sub(begun.elapsed()).as_secs_f64();
            (left.ceil() as u32).clamp(1, STATUS_SECONDS)
        };
        let lost = match status(seconds) {
            Ok(reply) => {
                let generation = reply.get("generation").map(Value::as_u64);
                match (reply["scan"].as_str(), generation) {
                    (Some("running"), Some(Some(1..))) => {
                        refreshing = true;
                        None
                    }
                    (Some("idle" | "ready"), None) => return Ok(Waited::Go { typed: false }),
                    (Some("idle" | "ready"), Some(Some(_))) => {
                        return Ok(Waited::Go { typed: true })
                    }
                    _ => return Err(refresh_error("status", &reply)),
                }
            }
            Err(error) if passing(&error) => {
                refreshing |= restart.seen();
                Some(error)
            }
            Err(error) => return Err(error),
        };
        let remaining = limit.saturating_sub(begun.elapsed());
        if remaining.is_zero() {
            return match lost {
                Some(error) if !refreshing => Err(error),
                _ => Ok(Waited::Pending(begun.elapsed().as_secs())),
            };
        }
        std::thread::sleep(remaining.min(pause));
        pause = (pause * 2).min(Duration::from_secs(2));
    }
}
