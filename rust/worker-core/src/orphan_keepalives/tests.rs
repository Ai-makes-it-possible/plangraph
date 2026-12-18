use super::{sweep, Process, Shape, MIN_AGE_SECONDS};

/// Exercise selection, stop requests, and the report using a fixed process table.
#[test]
fn reaps_only_old_idle_unprotected_keepalives_with_no_live_parent() {
    let orphan = Process {
        pid: 20,
        age_seconds: 43_200,
        shape: Shape::Tail,
        resident_bytes: 4096,
        cpu_ticks: 0,
        parent_gone: true,
        unprotected: true,
    };
    let table = [
        orphan,
        Process {
            pid: 21,
            shape: Shape::Sleep,
            ..orphan
        },
        Process {
            pid: 22,
            parent_gone: false,
            ..orphan
        },
        Process {
            pid: 23,
            cpu_ticks: 1,
            ..orphan
        },
        Process {
            pid: 24,
            unprotected: false,
            ..orphan
        },
        Process {
            pid: 25,
            age_seconds: 100,
            ..orphan
        },
    ];
    let mut stopped = Vec::new();
    let report = sweep(table, |process| {
        stopped.push(process.pid);
        true
    });
    assert_eq!(stopped, [20, 21]);
    assert_eq!(report.stale, 2);
    assert_eq!(report.resident_bytes, 8192);
    assert_eq!(report.rows[0].command, "tail -f /dev/null");
    assert_eq!(report.rows[0].age_seconds, 43_200);
    assert!(report.rows.iter().all(|row| row.stopped));
}

/// Preserve quiet scheduled ticks for the observation window and keep manual checks out of it.
#[test]
fn scheduled_samples_preserve_zero_counts_in_the_watchdog_journal() {
    let state = tempfile::tempdir().unwrap();
    let time = |seconds| chrono::DateTime::from_timestamp(seconds, 0).unwrap();
    let first = time(1_800_000_000);
    let next = time(1_800_000_120);
    let active = sweep(
        [Process {
            pid: 20,
            age_seconds: MIN_AGE_SECONDS,
            shape: Shape::Tail,
            resident_bytes: 4096,
            cpu_ticks: 0,
            parent_gone: true,
            unprotected: true,
        }],
        |_| true,
    );
    active.publish(state.path(), first, true).unwrap();
    let empty = sweep([], |_| panic!("an empty table has no candidates"));
    empty.publish(state.path(), next, false).unwrap();
    empty.publish(state.path(), next, true).unwrap();

    let journal = std::fs::read_to_string(state.path().join("orphan-keepalives.ndjson")).unwrap();
    let rows: Vec<serde_json::Value> = journal
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        rows,
        [
            serde_json::json!({
                "event": "sample", "time": first.to_rfc3339(),
                "stale": 1, "resident_bytes": 4096, "stopped": 1,
            }),
            serde_json::json!({
                "event": "sample", "time": next.to_rfc3339(),
                "stale": 0, "resident_bytes": 0, "stopped": 0,
            }),
        ],
    );
    let latest = std::fs::read(state.path().join("orphan-keepalives.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&latest).unwrap()["stale"],
        0
    );
}
