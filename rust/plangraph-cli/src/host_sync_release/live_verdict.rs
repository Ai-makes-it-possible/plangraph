//! The one verdict on the spawner of a rollout: whether its daemon is asked, and what the answer
//! means.
//!
//! It is asked while its installed unit is not known to be disabled, and on a host that restarts
//! also while it runs. A host without the unit file is not looked at. An asked daemon then:
//!
//! | answer                                                               | verdict |
//! |----------------------------------------------------------------------|---------|
//! | none: down, silent, `absent`, incomplete or without a version        | fails   |
//! | a check other than `binary` failed                                   | fails   |
//! | replaced program, restarts off, ready or stale only, its own version | passes  |
//! | stale only, otherwise                                                | fails   |
//! | ready, the installed version                                         | passes  |
//! | ready, another version                                               | fails   |
//!
//! A passing service that does not run the installed program is listed as `installed, not live`.
use super::super::binary_dir;
use super::{limit::rest, output};
use pg_worker_core::readiness_receipt::{parse, Receipt};
use std::{path::Path, process::Command, time::Instant};

/// Whether the run asks the spawner for readiness.
pub(super) fn held(restarts: bool, disabled: bool, running: bool) -> bool {
    !disabled || (restarts && running)
}

#[derive(Debug, PartialEq)]
enum Fault<'a> {
    Silent,
    Checks,
    Version {
        answered: &'a str,
        expected: &'a str,
    },
}

/// Judge an asked daemon's answer. `previous` is the version of the replaced program its main
/// process runs; only a host without restarts holds the daemon to it.
fn judge<'a>(
    said: Option<&'a Receipt>,
    installed: &'a str,
    restarts: bool,
    previous: Option<&'a str>,
) -> Result<(), Fault<'a>> {
    let left = previous.filter(|_| !restarts);
    let (answered, expected) = match said {
        Some(Receipt::Ready { version }) if left == Some(version.as_str()) => return Ok(()),
        Some(Receipt::Ready { version }) => (version, installed),
        Some(Receipt::Unready {
            version,
            stale: true,
            failed,
        }) if failed == &["binary"] => (version, left.ok_or(Fault::Checks)?),
        Some(Receipt::Unready { .. }) => return Err(Fault::Checks),
        Some(Receipt::Absent) | None => return Err(Fault::Silent),
    };
    if answered == expected {
        Ok(())
    } else {
        Err(Fault::Version { answered, expected })
    }
}

pub(super) struct Unready {
    pub(super) why: String,
    /// No daemon answered, so a starting one may still do so.
    pub(super) absent: bool,
}

/// The version of the replaced program that process `pid` still runs, asked of that very file.
/// Only the spawner's own program is asked.
pub(super) fn previous(pid: u32, name: &str, deadline: Instant) -> Option<String> {
    if name != "pg-spawnd" {
        return None;
    }
    let mut running = Command::new(format!("/proc/{pid}/exe"));
    let reply = output(running.arg("--version"), rest(deadline)).ok()?;
    let version = String::from_utf8_lossy(&reply.stdout).trim().to_owned();
    (reply.status.success() && !version.is_empty()).then_some(version)
}

/// Ask the running daemon whether it can launch and judge the answer. Returns the installed
/// version.
pub(super) fn ready(
    home: &Path,
    deadline: Instant,
    restarts: bool,
    previous: Option<&str>,
) -> Result<String, Unready> {
    let unanswered = |why: String| Unready { why, absent: true };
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
    match judge(receipt.as_ref(), &version, restarts, previous) {
        Ok(()) => Ok(version),
        Err(Fault::Silent) => Err(unanswered(format!(
            "not ready: no readiness answer ({}) {said}",
            reply.status
        ))),
        Err(fault) => Err(Unready {
            why: match fault {
                Fault::Version { answered, expected } => {
                    format!("not ready: answered version {answered} instead of {expected} {said}")
                }
                _ => format!("not ready: {said}"),
            },
            absent: false,
        }),
    }
}

/// Every combination of what a rollout sees, against the rows of the table above.
#[test]
fn every_row_of_the_verdict_table() {
    const INSTALLED: &str = "v2";
    const PREVIOUS: &str = "v1";
    let unready = |version: &str, stale, failed: &[&str]| Receipt::Unready {
        version: version.into(),
        stale,
        failed: failed.iter().map(|&name| name.into()).collect(),
    };
    let mut answers = vec![None, Some(Receipt::Absent)];
    for version in [INSTALLED, PREVIOUS, "v0"] {
        answers.push(Some(Receipt::Ready {
            version: version.into(),
        }));
        answers.push(Some(unready(version, true, &["binary"])));
        answers.push(Some(unready(version, true, &["binary", "codex"])));
        answers.push(Some(unready(version, false, &["codex"])));
    }
    let mut passing = 0;
    for restarts in [false, true] {
        for previous in [None, Some(PREVIOUS), Some(INSTALLED)] {
            for said in &answers {
                let expected = match said {
                    None | Some(Receipt::Absent) => false,
                    Some(Receipt::Ready { version }) => {
                        version == INSTALLED || (!restarts && previous == Some(version.as_str()))
                    }
                    Some(Receipt::Unready {
                        version, failed, ..
                    }) => !restarts && failed == &["binary"] && previous == Some(version.as_str()),
                };
                let verdict = judge(said.as_ref(), INSTALLED, restarts, previous);
                assert_eq!(
                    verdict.is_ok(),
                    expected,
                    "restarts {restarts} previous {previous:?} {said:?}"
                );
                passing += usize::from(expected);
            }
        }
    }
    assert!(passing > 0);
    for restarts in [false, true] {
        for disabled in [false, true] {
            for running in [false, true] {
                let asked = !disabled || (restarts && running);
                assert_eq!(held(restarts, disabled, running), asked);
            }
        }
    }
}
