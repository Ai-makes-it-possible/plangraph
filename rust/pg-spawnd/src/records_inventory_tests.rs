//! The count of writer places over a state folder that holds thousands of ended runs.
use super::super::{list_runs, read_open_runs, unbuilt_writers};
use crate::native_writer_policy::{decision, may_hold_place};
use pg_worker_core::writer_start::Unbuilt;
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

fn record(state: &Path, id: &str, fields: Value) {
    let mut record = json!({"run_id":id,"run_kind":"native-codex","role":"implement","started":1.0,
        "brief":"word \"quoted\" ".repeat(5_000)});
    for (name, value) in fields.as_object().unwrap() {
        record[name] = value.clone();
    }
    let folder = state.join("runs").join(id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("record.json"), record.to_string()).unwrap();
}

/// What the `capacity` rule of admission counts in `runs`, of 8 places.
fn counted(runs: Vec<Value>) -> Value {
    let request = json!({"profile":{},"card":{},"places":8,"runs":runs});
    decision(&request, "capacity").unwrap()
}

#[test]
fn the_count_over_thousands_of_ended_records_is_quick_and_equals_the_full_read() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    for number in 0..3_000 {
        let status = ["completed", "failed", "running"][number % 3];
        let id = format!("run-ended-{number}");
        record(state, &id, json!({"status":status,"ended":2.0}));
    }
    record(state, "run-live-1", json!({"status":"running"}));
    record(
        state,
        "run-live-2",
        json!({"status":"running","role":"fix"}),
    );
    record(
        state,
        "run-live-3",
        json!({"status":"waiting","ended":null}),
    );
    // Open, but no writer place.
    record(
        state,
        "run-review",
        json!({"status":"running","role":"review"}),
    );
    let released = json!({"status":"running","writer_place_released":true});
    record(state, "run-released", released);
    record(state, "run-queued", json!({"status":"queued"}));
    fs::write(state.join("runs/run-queued/parent.delivered"), "").unwrap();

    let start = Instant::now();
    let open = read_open_runs(state);
    let took = start.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");

    let full = list_runs(state);
    assert_eq!(full.len(), 3_006);
    assert_eq!(counted(full.clone()), json!([3, 8]));
    assert_eq!(counted(open.clone()), json!([3, 8]));
    let same: Vec<_> = full.into_iter().filter(may_hold_place).collect();
    assert_eq!(open, same);
}

/// A resume publishes `running` without the admission lock, so admission judges each record at
/// the moment it reads it. Here its read stops at an abandoned run that it settles, and a run
/// later in order starts again meanwhile.
#[test]
fn admission_counts_a_run_that_starts_again_while_it_reads() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    let abandoned = json!({"status":"running","role":"review","supervisor_pid":pid});
    record(state, "run-a", abandoned);
    record(state, "run-z", json!({"status":"queued"}));
    let journal = state.join("run-lifecycle");
    pg_worker_core::run::record_io::ensure_private_dir(&journal).unwrap();
    let held = pg_worker_core::lockfile::try_lock(&journal.join("lock"))
        .unwrap()
        .unwrap();

    let request = json!({"profile":{},"card":{},"places":8,"state":state});
    let counted = std::thread::scope(|scope| {
        let count = scope.spawn(|| decision(&request, "capacity").unwrap());
        // With the lock of the run it settles, the reader waits for the journal held here.
        let settling = state.join("runs/run-a/record.json.lock");
        let start = Instant::now();
        while !settling.exists() {
            assert!(start.elapsed() < Duration::from_secs(2), "nothing settled");
            std::thread::sleep(Duration::from_millis(1));
        }
        record(state, "run-z", json!({"status":"running"}));
        drop(held);
        count.join().unwrap()
    });
    assert_eq!(counted, json!([1, 8]));
}

#[test]
fn a_drive_is_asked_room_for_the_writers_still_to_build_here_alone() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    let drives = json!({"status":"running","cwd":"/fixture/work",
        "cargo_build":{"mount":"/fixture/build"}});
    record(state, "run-open", drives);
    record(
        state,
        "run-ended",
        json!({"status":"completed","ended":2.0}),
    );
    let built = json!({"status":"running","first_check_ended":true});
    record(state, "run-built", built);
    let copy = json!({"status":"running","origin_receipt":true});
    record(state, "run-copy", copy);
    let abandoned = json!({"status":"running","supervisor_pid":pid});
    record(state, "run-gone", abandoned);

    let open = Unbuilt {
        cwd: Some("/fixture/work".into()),
        build: Some("/fixture/build".into()),
    };
    assert_eq!(unbuilt_writers(state, None).unwrap(), [open]);
}
