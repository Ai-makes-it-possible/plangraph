use super::{sweep, Process, Shape};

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
