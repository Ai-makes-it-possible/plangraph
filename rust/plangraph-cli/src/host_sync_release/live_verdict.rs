//! The one verdict on the spawner of a rollout: whether its daemon is asked, which process has to
//! answer and what the answer means.
//!
//! It is asked while its installed unit is not known to be disabled, and on a host that restarts
//! also while it runs. A host without the unit file is not looked at. The receipt names the process
//! that served it. An asked daemon then, first row that applies:
//!
//! | answer                                                                | verdict |
//! |-----------------------------------------------------------------------|---------|
//! | none: down, silent, `absent`, incomplete or without a version         | fails   |
//! | served by another process than the unit's main process                | fails   |
//! | a failed check, other than `binary` as `stale`                        | fails   |
//! | only `binary` as `stale`, unless the program is replaced, restarts off | fails  |
//! | a version other than the one of the file the main process executes    | fails   |
//! | replaced program, restarts off                                        | passes  |
//! | a version other than the installed one                                | fails   |
//! | ready, or stale only as above                                         | passes  |
//!
//! A program is replaced when the main process does not execute the installed file, as a restored
//! `spawnd-previous` does not. A passing service of that kind is listed as `installed, not live`.
use super::super::binary_dir;
use super::{limit::rest, output, process::executes};
use pg_worker_core::readiness_receipt::{parse, served_by, Receipt};
use std::{path::Path, process::Command, time::Instant};

/// Whether the run asks the spawner for readiness.
pub(super) fn held(restarts: bool, disabled: bool, running: bool) -> bool {
    !disabled || (restarts && running)
}

/// The unit's main process, which a receipt is held against.
struct Main<'a> {
    /// 0 without one.
    pid: u32,
    /// It executes the installed file.
    current: bool,
    /// The version the file it executes says of itself, if it was asked and said one.
    own: Option<&'a str>,
}

#[derive(Debug, PartialEq)]
enum Fault<'a> {
    Silent,
    /// Another process than the main one served the receipt.
    Foreign,
    Checks,
    Version {
        answered: &'a str,
        expected: Option<&'a str>,
    },
}

/// Judge the receipt an asked daemon's socket gave, served by process `from`.
fn judge<'a>(
    said: Option<&'a Receipt>,
    from: Option<u32>,
    main: &Main<'a>,
    installed: &'a str,
    restarts: bool,
) -> Result<(), Fault<'a>> {
    // Only a host without restarts leaves a replaced program its own version and stale file.
    let left = !restarts && !main.current;
    let answered = match said {
        None | Some(Receipt::Absent) => return Err(Fault::Silent),
        _ if main.pid == 0 || from != Some(main.pid) => return Err(Fault::Foreign),
        Some(Receipt::Ready { version }) => version,
        Some(Receipt::Unready {
            version,
            stale: true,
            failed,
        }) if left && failed == &["binary"] => version,
        Some(Receipt::Unready { .. }) => return Err(Fault::Checks),
    };
    let expected = if main.own != Some(answered.as_str()) {
        main.own
    } else if !left && answered != installed {
        Some(installed)
    } else {
        return Ok(());
    };
    Err(Fault::Version { answered, expected })
}

/// What a passing spawner says and runs.
pub(super) struct Answer {
    /// The installed version.
    pub(super) version: String,
    /// The main process executes the installed file.
    pub(super) current: bool,
}

pub(super) struct Unready {
    pub(super) why: String,
    /// The unit's process has not answered, so a starting one may still do so.
    pub(super) absent: bool,
    /// No daemon gave a receipt at all.
    silent: bool,
}

impl Unready {
    /// Why `unit`, left running, fails the run. A silent daemon whose main process runs a
    /// replaced program (`replaced` says how) also names why it was not restarted and the
    /// command that does it.
    pub(super) fn left(self, unit: &str, replaced: Option<&str>, restarts: bool) -> String {
        let Some(replaced) = replaced.filter(|_| self.silent) else {
            return self.why;
        };
        let held = if restarts {
            "it has an open run"
        } else {
            "PLANGRAPH_RESTART_STALE_SERVICES=1 is not set"
        };
        format!(
            "{}: it {replaced} and gives no readiness answer; not restarted because {held}; when no run is open: systemctl --user restart {unit}",
            self.why.trim_end()
        )
    }
}

/// The version the program of process `pid` says of itself, asked of that very file.
fn own_version(pid: u32, deadline: Instant) -> Option<String> {
    let mut running = Command::new(format!("/proc/{pid}/exe"));
    let reply = output(running.arg("--version"), rest(deadline)).ok()?;
    let version = String::from_utf8_lossy(&reply.stdout).trim().to_owned();
    (reply.status.success() && !version.is_empty()).then_some(version)
}

/// Ask the running daemon whether it can launch and judge the answer against `pid`, the main
/// process of the unit.
pub(super) fn ready(
    home: &Path,
    pid: u32,
    deadline: Instant,
    restarts: bool,
) -> Result<Answer, Unready> {
    let unanswered = |why: String| Unready {
        why,
        absent: true,
        silent: false,
    };
    let bin = binary_dir(home).join("pg-spawnd");
    let run = |arg: &str| output(Command::new(&bin).arg(arg), rest(deadline)).map_err(unanswered);
    let version = String::from_utf8_lossy(&run("--version")?.stdout)
        .trim()
        .to_owned();
    let reply = run("ready")?;
    let said = String::from_utf8_lossy(&reply.stderr);
    let said = said.trim();
    // A ready receipt of a call that failed is no answer.
    let receipt = parse(&reply.stdout)
        .filter(|receipt| reply.status.success() || !matches!(receipt, Receipt::Ready { .. }));
    let from = served_by(&reply.stdout);
    // Only a program that serves the socket as the unit's main process is run.
    let own = (from == Some(pid))
        .then(|| own_version(pid, deadline))
        .flatten();
    let main = Main {
        pid,
        current: executes(pid, &bin),
        own: own.as_deref(),
    };
    match judge(receipt.as_ref(), from, &main, &version, restarts) {
        Ok(()) => Ok(Answer {
            current: main.current,
            version,
        }),
        Err(Fault::Silent) => Err(Unready {
            silent: true,
            ..unanswered(format!(
                "not ready: no readiness answer ({}) {said}",
                reply.status
            ))
        }),
        Err(Fault::Foreign) => {
            let from = from.map_or_else(|| "unnamed".into(), |from| from.to_string());
            Err(unanswered(format!(
                "not ready: answered by process {from} instead of the unit's main process {pid} {said}"
            )))
        }
        Err(fault) => Err(Unready {
            why: match fault {
                Fault::Version { answered, expected } => {
                    let expected = expected.unwrap_or("one its program says");
                    format!("not ready: answered version {answered} instead of {expected} {said}")
                }
                _ => format!("not ready: {said}"),
            },
            absent: false,
            silent: false,
        }),
    }
}

/// Every combination of what a rollout sees. What passes is listed here, row by row.
#[test]
fn every_row_of_the_verdict_table() {
    const INSTALLED: &str = "v2";
    const UNIT: u32 = 7;
    let receipt = |kind: &str, version: &str| {
        let unready = |stale, failed: &[&str]| Receipt::Unready {
            version: version.into(),
            stale,
            failed: failed.iter().map(|&name| name.into()).collect(),
        };
        match kind {
            "none" => None,
            "absent" => Some(Receipt::Absent),
            "ready" => Some(Receipt::Ready {
                version: version.into(),
            }),
            "stale only" => Some(unready(true, &["binary"])),
            "stale and codex" => Some(unready(true, &["binary", "codex"])),
            "binary not stale" => Some(unready(false, &["binary"])),
            _ => Some(unready(false, &["codex"])),
        }
    };
    // The main process: does it execute the installed file, and what version does that file say.
    let programs = [
        ("installed", true, Some(INSTALLED)),
        ("older", false, Some("v1")),
        ("same version", false, Some(INSTALLED)),
        ("unasked", false, None),
    ];
    let passing = [
        // restarts, program, answer, version
        (false, "installed", "ready", "v2"),
        (true, "installed", "ready", "v2"),
        (false, "older", "ready", "v1"),
        (false, "older", "stale only", "v1"),
        (false, "same version", "ready", "v2"),
        (false, "same version", "stale only", "v2"),
        (true, "same version", "ready", "v2"),
    ];
    let kinds = [
        "none",
        "absent",
        "ready",
        "stale only",
        "stale and codex",
        "binary not stale",
        "codex",
    ];
    let mut passed = 0;
    for restarts in [false, true] {
        for (program, current, own) in programs {
            let main = Main {
                pid: UNIT,
                current,
                own,
            };
            for kind in kinds {
                for version in [INSTALLED, "v1", "v0"] {
                    for from in [Some(UNIT), Some(UNIT + 1), None] {
                        let said = receipt(kind, version);
                        let row = (restarts, program, kind, version);
                        let expected = from == Some(UNIT) && passing.contains(&row);
                        let verdict = judge(said.as_ref(), from, &main, INSTALLED, restarts);
                        assert_eq!(verdict.is_ok(), expected, "{row:?} from {from:?}");
                        passed += usize::from(expected);
                    }
                }
            }
        }
    }
    assert_eq!(passed, passing.len());
    for restarts in [false, true] {
        for disabled in [false, true] {
            for running in [false, true] {
                let asked = !disabled || (restarts && running);
                assert_eq!(held(restarts, disabled, running), asked);
            }
        }
    }
}
