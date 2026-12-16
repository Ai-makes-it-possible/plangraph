use super::*;
use serde_json::json;
use std::fs;

#[test]
fn helper_sweep_keeps_live_and_unowned_processes() {
    let fixture = tempfile::tempdir().unwrap();
    let proc = fixture.path().join("proc");
    let state = fixture.path().join("state");
    fs::create_dir(&proc).unwrap();
    let owner = |id: &str, status: &str, pid: u32, start: u64| {
        let dir = state.join("runs").join(id);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("record.json");
        fs::write(
            &path,
            json!({"run_id":id,"status":status,"pid":pid,"pid_start":start,
            "ended":(status == "completed").then_some(1)})
            .to_string(),
        )
        .unwrap();
        path
    };
    let stat = |pid: u32, start: u64, group: u32| {
        format!("{pid} (fixture) S 1 {group} {}{start} 0\n", "0 ".repeat(16))
    };
    let dead = owner("run-dead", "completed", 303, 11);
    let live = owner("run-live", "running", 304, 12);
    let late = owner("run-late", "completed", 305, 13);
    fs::create_dir(proc.join("304")).unwrap();
    fs::write(proc.join("304/stat"), stat(304, 12, 304)).unwrap();
    fs::create_dir(proc.join("305")).unwrap();
    fs::write(proc.join("305/stat"), stat(305, 13, 305)).unwrap();
    for (pid, owner) in [
        (410, Some(&dead)),
        (411, Some(&live)),
        (412, None),
        (413, Some(&late)),
    ] {
        let dir = proc.join(pid.to_string());
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("stat"), stat(pid, 100 + u64::from(pid), pid)).unwrap();
        fs::write(dir.join("cmdline"), b"node\0@playwright/mcp\0").unwrap();
        fs::write(dir.join("status"), "VmRSS:\t32 kB\n").unwrap();
        if let Some(path) = owner {
            fs::write(
                dir.join("environ"),
                format!("{OWNER_ENV}={}\0", path.display()),
            )
            .unwrap();
        }
    }
    let mut stopped = Vec::new();
    let report = sweep_with(
        &proc,
        &state,
        &["@playwright/mcp"],
        2,
        |pid, start, group| {
            stopped.push((pid, start, group));
            true
        },
    )
    .unwrap();
    assert_eq!(stopped, [(410, 510, 410)]);
    assert_eq!(report.count, 4);
    assert_eq!(report.rss_kib, 128);
    assert_eq!(report.unowned, 1);
    assert_eq!(report.signalled, 1);
    assert!(report.alarm);
}
