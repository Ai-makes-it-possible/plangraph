use super::*;
use std::os::unix::process::ExitStatusExt;

/// One stopped Cargo process produces a single logical alarm and clears the latch on resume.
#[test]
fn hand_writer_pressure_records_stopped_builds() {
    let fixture = tempfile::tempdir().unwrap();
    let cargo = fixture.path().join("cargo");
    crate::executable_test_support::write_ready_executable(&cargo, fs::read("/bin/sh").unwrap());
    let mut child = Command::new(cargo)
        .args(["-c", "kill -STOP $$"])
        .spawn()
        .unwrap();
    let pid = child.id();
    let mut status = 0;
    // SAFETY: waitpid receives our child's PID and a valid status pointer.
    assert_eq!(
        unsafe { libc::waitpid(pid as i32, &mut status, libc::WUNTRACED) },
        pid as i32
    );
    assert_eq!(
        std::process::ExitStatus::from_raw(status).stopped_signal(),
        Some(libc::SIGSTOP)
    );
    let tick = || {
        tick_with(
            fixture.path(),
            [fixture.path().to_path_buf()],
            BTreeMap::new(),
            vec![],
            vec![],
            true,
            disk_pressure::Limits::new(1, 2, 3).unwrap(),
            None,
            &|_| {
                Ok(DiskSpace {
                    free: 10,
                    total: 20,
                })
            },
            || Ok(()),
            |_| Ok(()),
        )
        .unwrap();
    };
    let ledger = fixture.path().join("disk-build-pressure.json");
    let snapshot =
        || serde_json::from_slice::<serde_json::Value>(&fs::read(&ledger).unwrap()).unwrap();
    let outbox = fixture.path().join("watchdog/outbox");
    let alarms = || {
        fs::read_dir(&outbox)
            .into_iter()
            .flatten()
            .map(|row| {
                serde_json::from_slice::<serde_json::Value>(&fs::read(row.unwrap().path()).unwrap())
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    let during_stop = std::panic::catch_unwind(|| {
        tick();
        assert!(alarms().is_empty());
        let save_old_start = |gap: u64| {
            let mut row = snapshot();
            let last = &mut row["stopped_builds"]["last_at"];
            *last = (last.as_u64().unwrap() - gap).into();
            let since = row["stopped_builds"]["since"].as_object_mut().unwrap();
            let start = since
                .iter_mut()
                .find(|(id, _)| id.starts_with(&format!("{pid}/")))
                .unwrap()
                .1;
            *start = (start.as_u64().unwrap() - 11 * 60).into();
            fs::write(&ledger, serde_json::to_vec(&row).unwrap()).unwrap();
        };
        save_old_start(120);
        tick();
        assert!(alarms().is_empty());
        save_old_start(60);
        tick();
        save_old_start(120);
        tick();
        tick();
        let queued = alarms();
        assert_eq!(queued.len(), 2, "one alert per recipient: {queued:?}");
        assert!(queued
            .iter()
            .all(|row| row["message"] == "builds stopped for more than 10 minutes"));
        assert_eq!(snapshot()["stopped_builds"]["alerted"], true);
    });
    // SAFETY: the stopped child remains ours until wait.
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGCONT) }, 0);
    child.wait().unwrap();
    if let Err(error) = during_stop {
        std::panic::resume_unwind(error);
    }
    tick();
    tick();
    assert_eq!(snapshot()["stopped_builds"]["alerted"], false);
    assert_eq!(alarms().len(), 2);
}
