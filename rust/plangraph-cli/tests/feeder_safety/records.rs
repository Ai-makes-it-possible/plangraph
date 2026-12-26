//! What one tick costs on a computer with many ended runs: the record files it opens and the
//! child programs it starts, counted from outside by the kernel, do not follow their number.

use super::*;
use std::collections::BTreeMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

const HOST: &str = "fixture-writer";
const RUNS: &str = ".local/state/plangraph/runs";
const INDEX: &str = ".local/state/plangraph/feeder/ended-runs.json";

/// The kernel's account of the files opened in some directories.
struct Opens(libc::c_int);

impl Opens {
    fn watch(dirs: &[PathBuf]) -> Self {
        // SAFETY: plain syscalls on a descriptor this value owns and closes.
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        assert!(fd >= 0, "{}", std::io::Error::last_os_error());
        for dir in dirs {
            let path = CString::new(dir.as_os_str().as_bytes()).unwrap();
            // SAFETY: `path` is a NUL-terminated string that outlives the call.
            let watch = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), libc::IN_OPEN) };
            assert!(watch >= 0, "{}", std::io::Error::last_os_error());
        }
        Self(fd)
    }

    /// How often each file name was opened since the watch began.
    fn by_name(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        let mut buffer = [0u8; 4096];
        loop {
            // SAFETY: the kernel writes at most `buffer.len()` bytes into `buffer`.
            let read = unsafe { libc::read(self.0, buffer.as_mut_ptr().cast(), buffer.len()) };
            if read <= 0 {
                return counts;
            }
            let mut at = 0;
            while at < read as usize {
                let word = |offset: usize| {
                    u32::from_ne_bytes(buffer[at + offset..at + offset + 4].try_into().unwrap())
                };
                let (mask, length) = (word(4), word(12) as usize);
                assert_eq!(mask & libc::IN_Q_OVERFLOW, 0, "events were lost");
                let name = &buffer[at + 16..at + 16 + length];
                let name = name.split(|byte| *byte == 0).next().unwrap_or_default();
                if mask & libc::IN_ISDIR == 0 && !name.is_empty() {
                    *counts
                        .entry(String::from_utf8_lossy(name).into_owned())
                        .or_insert(0) += 1;
                }
                at += 16 + length;
            }
        }
    }
}

impl Drop for Opens {
    fn drop(&mut self) {
        // SAFETY: the descriptor belongs to this value.
        unsafe { libc::close(self.0) };
    }
}

fn record(feeder: &Feeder, id: &str, body: impl AsRef<[u8]>) {
    let dir = feeder.at(RUNS).join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("record.json"), body).unwrap();
}

fn ended(feeder: &Feeder, numbers: std::ops::Range<usize>) {
    for n in numbers {
        let id = format!("run-old{n}");
        let row = json!({"run_id":id,"status":"failed","ended":2.0,"started":1.0,
            "role":"review","host":HOST,"events":vec!["x"; 50]});
        record(feeder, &id, row.to_string());
    }
}

fn writer(feeder: &Feeder, id: &str, status: &str, item: &str) {
    let row = json!({"run_id":id,"status":status,"ended":null,"started":1.0,
        "role":"implement","run_kind":"native-codex","host":HOST,"item_key":item});
    record(feeder, id, row.to_string());
}

/// A computer with two writer places, both taken: one writer runs and one waits.
fn busy_computer(old: usize) -> Feeder {
    let feeder = Feeder::new(HOST);
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    feeder.write(
        "policy.toml",
        policy.replace(&format!("{HOST} = 1"), &format!("{HOST} = 2")),
    );
    ended(&feeder, 0..old);
    writer(&feeder, "run-busy", "running", "plangraph:AAA-1");
    writer(&feeder, "run-wait", "waiting", "plangraph:AAA-2");
    feeder
}

/// Whether the tick found both writer places taken.
fn full(row: &Value) -> bool {
    row["refusals"]
        .as_array()
        .is_some_and(|reasons| reasons.iter().any(|reason| reason == "max_writers"))
}

/// The tick of the timer: dry, and recorded.
fn tick(feeder: &Feeder) -> Value {
    let output = feeder
        .feed_command()
        .args(FIXED_FACTS)
        .args(["--dry-run", "--record-shadow"])
        .output()
        .unwrap();
    assert!(!feeder.at("unexpected").exists(), "{output:?}");
    tick_row(&output)
}

/// The record files opened and the child scripts opened by one tick.
fn costed_tick(feeder: &Feeder) -> (usize, BTreeMap<String, usize>, Value) {
    let records: Vec<PathBuf> = fs::read_dir(feeder.at(RUNS))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let records = Opens::watch(&records);
    let programs = Opens::watch(&[feeder.at("bin")]);
    let row = tick(feeder);
    let opened = records.by_name().remove("record.json").unwrap_or(0);
    (opened, programs.by_name(), row)
}

#[test]
fn ended_runs_cost_a_tick_no_reads_and_no_programs_however_many_they_are() {
    let feeder = busy_computer(500);
    // The first tick learns which records have ended.
    tick(&feeder);

    let (reads, programs, row) = costed_tick(&feeder);
    assert!(reads > 0 && reads <= 8, "{reads} record reads");
    let started: usize = programs.values().sum();
    assert!(started > 0 && started <= 20, "{programs:?}");
    assert!(full(&row), "both writers count: {row}");

    ended(&feeder, 500..1000);
    tick(&feeder);
    let (more_reads, more_programs, row) = costed_tick(&feeder);
    assert!(full(&row), "{row}");
    assert_eq!(more_reads, reads);
    assert_eq!(more_programs, programs);
}

#[test]
fn an_ended_record_that_changes_is_read_again() {
    let feeder = busy_computer(3);
    fs::remove_dir_all(feeder.at(RUNS).join("run-wait")).unwrap();
    let row = tick(&feeder);
    assert!(!full(&row), "one place is free: {row}");
    // A resumed run reopens its own record.
    writer(&feeder, "run-old1", "running", "plangraph:AAA-2");
    let row = tick(&feeder);
    assert!(full(&row), "{row}");
}

#[test]
fn an_unreadable_record_names_its_source_also_after_it_was_known_as_ended() {
    for (body, kind) in [
        ("{torn", "invalid_json"),
        (r#"{"run_id":"run-old1"}"#, "missing_status"),
        (r#"{"status":"failed"}"#, "missing_run_id"),
        ("[]", "not_an_object"),
    ] {
        let feeder = busy_computer(3);
        tick(&feeder);
        record(&feeder, "run-old1", body);
        let row = tick(&feeder);
        assert_eq!(row["reason"], "writers_unreadable", "{row}");
        assert_eq!(
            row["unreadable_source"],
            format!("run record run-old1: {kind}"),
            "{row}"
        );
    }
}

#[test]
fn a_damaged_index_of_ended_runs_is_rebuilt() {
    let feeder = busy_computer(3);
    tick(&feeder);
    assert!(feeder.at(INDEX).is_file());
    feeder.write(INDEX, "junk");
    assert!(full(&tick(&feeder)));
    serde_json::from_slice::<Value>(&fs::read(feeder.at(INDEX)).unwrap()).unwrap();
}

#[test]
fn a_dry_tick_that_records_nothing_keeps_no_index() {
    let feeder = busy_computer(3);
    let output = feeder
        .feed_command()
        .args(FIXED_FACTS)
        .arg("--dry-run")
        .output()
        .unwrap();
    assert!(full(&tick_row(&output)));
    assert!(!feeder.at(INDEX).exists());
}

/// The spawner's listing answers for the other computers only: this computer's records are not
/// in the state folder it is given.
#[test]
fn the_spawner_listing_is_given_no_local_record() {
    let feeder = busy_computer(3);
    feeder.script(
        "python3",
        r#"
case "$*" in
    *'cli ps'*)
        [ -n "$PLANGRAPH_SPAWN_STATE" ] && [ ! -e "$PLANGRAPH_SPAWN_STATE/runs" ] || exit 1
        printf '{"runs":[]}' ;;
    *) printf '[]' ;;
esac
"#,
    );
    let row = tick(&feeder);
    assert!(full(&row), "{row}");
}

/// A tick that may start finishes abandoned runs, as the spawner's listing did for it.
#[test]
fn a_tick_that_may_start_has_each_running_record_reconciled() {
    let feeder = busy_computer(3);
    feeder.script("publisher", "printf '%s\\n' \"$*\" >> \"$HOME/reconciled\"");
    let output = feeder
        .mechanical_command(FIXED_FACTS)
        .env("PLANGRAPH_LIFECYCLE_PUBLISHER", feeder.at("bin/publisher"))
        .env("FIXTURE_RECEIPT", "{}")
        .output()
        .unwrap();
    assert!(full(&tick_row(&output)));
    let asked = fs::read_to_string(feeder.at("reconciled")).unwrap();
    assert!(
        asked.contains("reconcile-supervisors run-busy\n"),
        "{asked}"
    );
    for quiet in ["run-wait", "run-old"] {
        assert!(!asked.contains(quiet), "{asked}");
    }
}
