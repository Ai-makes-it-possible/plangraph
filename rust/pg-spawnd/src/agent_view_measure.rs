//! The measurement of this computer as a process of its own under one time limit, so that a
//! file system or a program that hangs costs neither the agent rows nor the answer of this
//! computer. The measuring process leads a session of its own, and the collector ends every
//! process of that session before it goes on, however the measurement ended.
use super::agent_view_resources::{Configured, Section, Sources, MEASURED, SECTIONS};
use pg_worker_core::host_probe::{probe_load_optional, HostProbe};
use pg_worker_core::settings_receipt::{self, FIELD, SSH_OPTION};
use serde_json::{json, Map, Value};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// What the whole measurement may take at most.
const LIMIT: Duration = Duration::from_secs(3);

/// The time of one measurement: never more than a quarter of what the caller of the collection
/// gives one computer. The scan of the process table has the same limit.
pub(super) fn budget() -> Duration {
    LIMIT.min(super::agent_view_remote::time_limit() / 4)
}

/// Until when the collector reads a measurement of share `budget` started at `start`, and until
/// when it waits for its session to end. The reading goes on past the measuring process's own
/// end, and both waits stay within the share.
fn collector_waits(start: Instant, budget: Duration) -> (Instant, Instant) {
    (start + budget - budget / 12, start + budget)
}

/// The measuring process. It ends before `deadline`, milliseconds since the epoch, at which
/// the collector stops waiting.
pub(super) fn report(
    home: &Path,
    state: &Path,
    deadline: &str,
    capture_receipts: bool,
    out: &mut dyn Write,
) -> Result<(), String> {
    let deadline = deadline.parse().map_err(|_| "invalid measure deadline")?;
    let left = (UNIX_EPOCH + Duration::from_millis(deadline))
        .duration_since(SystemTime::now())
        .unwrap_or_default();
    measure(
        home.to_owned(),
        state.to_owned(),
        Instant::now() + left,
        Configured::read,
        || probe_load_optional("local", Path::new("/proc")).ok(),
        MeasurementPlan {
            sections: &MEASURED,
            capture_receipts,
        },
        out,
    )
}

/// The resource sections to measure and whether to include private Settings receipts.
struct MeasurementPlan {
    sections: &'static [Section],
    capture_receipts: bool,
}

/// Read the registry and `/proc` once, then print each section as one line as soon as it is
/// known. A section that hangs holds back only itself, and not what it reported before. A line
/// that is not the whole of its section says `cut`. The programs that the sections run are
/// ended a third of the budget before `until`, and this returns a sixth before it.
fn measure(
    home: PathBuf,
    state: PathBuf,
    until: Instant,
    registry: impl FnOnce(&Path) -> Configured + Send + 'static,
    probe: impl FnOnce() -> Option<HostProbe> + Send + 'static,
    plan: MeasurementPlan,
    out: &mut dyn Write,
) -> Result<(), String> {
    let MeasurementPlan {
        sections,
        capture_receipts,
    } = plan;
    let before = |part: u32| {
        until
            .checked_sub(budget() / part)
            .unwrap_or_else(Instant::now)
    };
    let (commands, end) = (before(3), before(6));
    let (sender, lines) = mpsc::channel();
    if capture_receipts {
        let (sender, state) = (sender.clone(), state.clone());
        thread::spawn(move || {
            if let Some(receipt) =
                settings_receipt::read_placement(&state, chrono::Utc::now().timestamp())
            {
                let _ = sender.send(json!({FIELD:[receipt]}));
            }
        });
    }
    thread::spawn(move || {
        let from = Arc::new(Sources {
            host: registry(&home),
            probe: probe(),
            home,
            state,
            until: commands,
        });
        for &(name, section) in sections {
            let (sender, from) = (sender.clone(), from.clone());
            thread::spawn(move || {
                let send = |mut found: Value, cut: bool| {
                    if cut {
                        found["cut"] = true.into();
                    }
                    let _ = sender.send(json!({name: found}));
                };
                let found = section(&from, &|part| {
                    let numbers = part.as_object().into_iter().flat_map(Map::values);
                    if numbers.into_iter().any(|number| !number.is_null()) {
                        send(part, true);
                    }
                });
                // One whose programs were ended at their limit before it had a number in use
                // is cut off like one that never answers; what it has all the same stays.
                let cut = Instant::now() >= from.until && found["used"].is_null();
                send(found, cut);
            });
        }
    });
    let mut written = Ok(());
    while let Ok(line) = lines.recv_timeout(end.saturating_duration_since(Instant::now())) {
        // A collector that is gone reads nothing more. The measurement still goes on to its
        // own end, since only it ends the programs that its sections run.
        written = written.and_then(|()| writeln!(out, "{line}").and_then(|()| out.flush()));
    }
    written.map_err(|error| error.to_string())
}

/// Let the child lead a new session: what it starts stays in it, in whatever process group.
#[cfg(unix)]
fn lead_session(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: the child calls only setsid, a kernel operation, before exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn lead_session(_: &mut Command) {}

/// The failed source that stands for a section: its name without the unit.
fn source(section: &str) -> &str {
    section.trim_end_matches("_gb")
}

/// Whether a failed source is about a number of the computer, not about its agent rows.
pub(super) fn about_a_number(failed: &Value) -> bool {
    MEASURED
        .iter()
        .any(|(name, _)| failed["source"] == source(name))
}

/// A measurement under way.
pub(super) struct Measurement {
    lines: mpsc::Receiver<String>,
    process: Option<Child>,
    read_until: Instant,
    until: Instant,
}

/// Start measuring this computer in a process of its own.
pub(super) fn start(state: &Path, capture_receipts: bool) -> Measurement {
    let budget = budget();
    let (read_until, until) = collector_waits(Instant::now(), budget);
    let deadline = (SystemTime::now() + budget)
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .to_string();
    let mut process = env::current_exe()
        .and_then(|program| {
            let mut command = Command::new(program);
            command
                .args(["agents-view", "--measure", &deadline, "--state"])
                .arg(state)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            if capture_receipts {
                command.arg(SSH_OPTION);
            }
            lead_session(&mut command);
            command.spawn()
        })
        .ok();
    let (sender, lines) = mpsc::channel();
    if let Some(stdout) = process.as_mut().and_then(|child| child.stdout.take()) {
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
    }
    Measurement {
        lines,
        process,
        read_until,
        until,
    }
}

impl Measurement {
    /// The numbers that arrived within the time limit, waiting only for what is left of it,
    /// the Windows drive that limits the disk, if one does, and one failed source for each
    /// section that was cut off: what is late is null and named.
    pub(super) fn finish(self) -> (Value, Option<String>, Vec<Value>) {
        let mut found = Map::new();
        while let Ok(line) = self
            .lines
            .recv_timeout(self.read_until.saturating_duration_since(Instant::now()))
        {
            if let Ok(Value::Object(section)) = serde_json::from_str(&line) {
                found.extend(section);
            }
        }
        let why = match self.process {
            Some(_) => "timeout",
            None => "unreadable",
        };
        let late: Vec<_> = MEASURED
            .iter()
            .filter(|(name, _)| match found.get(*name) {
                // Rows of disks may have come ahead; a list that never came is named by `enter`.
                Some(part) => part["cut"] == true && part.get("rows") != Some(&Value::Null),
                None => SECTIONS.iter().any(|(number, _)| number == name),
            })
            .map(|(name, _)| json!({"source":source(name),"reason":why}))
            .collect();
        let disks = found.get_mut("disks").map(|section| section["rows"].take());
        let found = Value::Object(found);
        let mut numbers = super::agent_view_projection::resources(&found);
        if let Some(disks) = disks {
            numbers["disks"] = disks;
        }
        if let Some(loads) = found.get(FIELD) {
            numbers[FIELD] = loads.clone();
        }
        let drive = found["disk_gb"]["limited_by_drive"].as_str();
        let drive = drive.map(str::to_owned);
        (numbers, drive, late)
    }
}

impl Drop for Measurement {
    /// End the measuring process and everything it started, also when it has ended by itself.
    fn drop(&mut self) {
        let Some(mut process) = self.process.take() else {
            return;
        };
        // Not yet reaped, the child holds its number, which is also that of its session.
        #[cfg(target_os = "linux")]
        let _ = pg_worker_core::run::group_member::end_session(process.id(), self.until);
        // A process stuck in a file system call cannot be waited for.
        let _ = process.kill();
        let _ = process.try_wait();
    }
}

#[cfg(test)]
#[path = "agent_view_places_tests.rs"]
mod places_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The wait for the end of the session is part of the share, not added to it.
    #[test]
    fn the_wait_for_the_session_to_end_stays_within_the_share() {
        let start = Instant::now();
        for budget in [LIMIT, Duration::from_millis(250)] {
            let (read, end) = collector_waits(start, budget);
            assert_eq!(end, start + budget);
            // The measuring process ends by itself a sixth of the share before its end.
            assert!(start + budget - budget / 6 < read && read < end);
        }
    }

    /// The clean-up gets only what is left of the share, and here that is next to nothing.
    #[cfg(target_os = "linux")]
    #[test]
    fn ending_the_measurement_does_not_outlast_its_share() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30 & sleep 30"]);
        lead_session(&mut command);
        let process = command.spawn().unwrap();
        let session = process.id();
        let measurement = Measurement {
            lines: mpsc::channel().1,
            process: Some(process),
            read_until: Instant::now(),
            until: Instant::now() + Duration::from_millis(5),
        };
        let start = Instant::now();
        drop(measurement);
        let took = start.elapsed();
        // What the time did not allow is ended here.
        let later = Instant::now() + Duration::from_secs(5);
        pg_worker_core::run::group_member::end_session(session, later).unwrap();
        assert!(took < Duration::from_millis(400), "{took:?}");
    }

    /// What a section read in time stays beside the reason, whether it then hangs or comes
    /// back without its number in use.
    #[test]
    fn numbers_read_in_time_stay_when_a_section_is_cut_off() {
        const PARTS: [Section; 4] = [
            ("cores", |_, early| {
                early(json!({"used":1.5,"total":8}));
                thread::sleep(Duration::from_secs(60));
                json!({})
            }),
            ("memory_gb", |_, _| json!({"used":null,"total":31.0})),
            ("disk_gb", |_, _| {
                thread::sleep(Duration::from_secs(60));
                json!({})
            }),
            ("places", |from, _| {
                thread::sleep(from.until.saturating_duration_since(Instant::now()));
                json!({"used":null,"allowed":5})
            }),
        ];
        let home = tempfile::tempdir().unwrap();
        let mut printed = Vec::new();
        let until = Instant::now() + LIMIT;
        measure(
            home.path().to_owned(),
            home.path().join("state"),
            until,
            Configured::read,
            || None,
            MeasurementPlan {
                sections: &PARTS,
                capture_receipts: false,
            },
            &mut printed,
        )
        .unwrap();
        let (sender, lines) = mpsc::channel();
        for line in String::from_utf8(printed).unwrap().lines() {
            sender.send(line.to_owned()).unwrap();
        }
        drop(sender);
        let measurement = Measurement {
            lines,
            process: None,
            read_until: until,
            until,
        };
        let (numbers, _, late) = measurement.finish();
        let late: Vec<_> = late.iter().map(|failed| &failed["source"]).collect();
        assert_eq!(late, ["cores", "disk", "places"]);
        assert_eq!(
            numbers["cores"],
            json!({"used":1.5,"allowed":null,"total":8})
        );
        assert_eq!(numbers["memory_gb"]["total"], 31.0);
        assert_eq!(numbers["places"], json!({"used":null,"allowed":5}));
    }

    /// Every section works from the one reading of the registry and of `/proc`.
    #[test]
    fn one_measurement_reads_the_registry_and_proc_once() {
        let home = tempfile::tempdir().unwrap();
        let reads = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
        let (registry, probe) = (reads.clone(), reads.clone());
        let mut printed = Vec::new();
        measure(
            home.path().to_owned(),
            home.path().join("state"),
            Instant::now() + LIMIT,
            move |home| {
                registry[0].fetch_add(1, Ordering::SeqCst);
                Configured::read(home)
            },
            move || {
                probe[1].fetch_add(1, Ordering::SeqCst);
                None
            },
            MeasurementPlan {
                sections: &SECTIONS,
                capture_receipts: false,
            },
            &mut printed,
        )
        .unwrap();
        assert_eq!(String::from_utf8(printed).unwrap().lines().count(), 4);
        assert_eq!(reads[0].load(Ordering::SeqCst), 1);
        assert_eq!(reads[1].load(Ordering::SeqCst), 1);
    }
}
