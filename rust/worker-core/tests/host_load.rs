//! Load counters of a computer and the rates between two readings, on a made-up `/proc`.

use pg_worker_core::host_load::{collect, configured_units, parse_restarts, rates, Counters};
use std::{collections::BTreeMap, fs, path::Path};

/// One process line of `/proc/<pid>/stat`: name, user and system ticks and start tick.
fn process(proc_root: &Path, pid: u32, name: &str, ticks: u64, start: u64) {
    let dir = proc_root.join(pid.to_string());
    fs::create_dir_all(&dir).unwrap();
    let middle = "S 1 1 1 0 -1 0 0 0 0 0";
    let line = format!("{pid} ({name}) {middle} {ticks} 0 0 0 20 0 1 0 {start} 0 0\n");
    fs::write(dir.join("stat"), line).unwrap();
}

/// One reading from a made-up /proc.
fn reading(proc_root: &Path, uptime: u64, busy: u64, created: u64, units: &str) -> Counters {
    fs::create_dir_all(proc_root.join("sys/kernel/random")).unwrap();
    fs::write(proc_root.join("sys/kernel/random/boot_id"), "boot-a\n").unwrap();
    fs::write(proc_root.join("uptime"), format!("{uptime}.00 1.00\n")).unwrap();
    let stat = format!("cpu  {busy} 0 0 9 0 0 0\nctxt 5\nprocesses {created}\n");
    fs::write(proc_root.join("stat"), stat).unwrap();
    collect(proc_root, 100, Ok(parse_restarts("user", units)))
}

const UNITS: &str = "Id=poller.service\nNRestarts=1\n\nId=quiet.service\nNRestarts=0\n";

/// Rates of the three load patterns.
#[test]
fn a_build_burst_a_polling_loop_and_a_restarting_unit_show_as_numbers() {
    let build = tempfile::tempdir().unwrap();
    process(build.path(), 10, "rustc", 100, 500);
    let first = reading(build.path(), 1000, 1000, 50, UNITS);
    // 60 s later: the compiler used 120 CPU seconds, a second one started meanwhile.
    process(build.path(), 10, "rustc", 6_100, 500);
    process(build.path(), 11, "rustc", 6_000, 100_100);
    let second = reading(
        build.path(),
        1060,
        13_600,
        1_250,
        &UNITS.replace("NRestarts=1", "NRestarts=4"),
    );

    let load = rates(Some(&first), &second);

    assert_eq!(load.creations_per_s, Some(20.0));
    let groups = load.cpu_cores.unwrap();
    assert_eq!(groups["build"], 2.0);
    assert_eq!(groups["unattributed"], 0.1);
    assert_eq!(
        load.restarts,
        Some(BTreeMap::from([("user/poller.service".to_owned(), 3)]))
    );
    assert!(load.unavailable.is_empty(), "{:?}", load.unavailable);
}

/// Reset, reboot and missing counters.
#[test]
fn a_counter_reset_gives_no_spike_and_a_missing_counter_is_unavailable() {
    let host = tempfile::tempdir().unwrap();
    let first = reading(host.path(), 1000, 1000, 9_000_000, UNITS);
    let reset = reading(host.path(), 1060, 1100, 40, UNITS);
    let load = rates(Some(&first), &reset);
    assert_eq!(load.creations_per_s, None);
    assert_eq!(load.unavailable["creations"], "counter reset");

    // A reboot rebases every counter, however large the new numbers are.
    let rebooted = Counters {
        boot_id: Some("boot-b".into()),
        ..reset.clone()
    };
    let load = rates(Some(&first), &rebooted);
    assert_eq!(
        (load.creations_per_s, load.cpu_cores, load.restarts),
        (None, None, None)
    );

    fs::write(host.path().join("uptime"), "1120.00 1.00\n").unwrap();
    fs::remove_file(host.path().join("stat")).unwrap();
    let blind = collect(host.path(), 100, Err("systemctl not found".into()));
    let load = rates(Some(&reset), &blind);
    assert_eq!((load.creations_per_s, load.restarts), (None, None));
    assert_eq!(load.unavailable["restarts"], "systemctl not found");
    assert!(load.unavailable.contains_key("creations"));

    assert_eq!(
        rates(None, &reset).unavailable["creations"],
        "no earlier reading"
    );
}

/// Only the fixed group of a program is kept.
#[test]
fn programs_are_counted_in_fixed_groups_without_their_names_or_arguments() {
    let host = tempfile::tempdir().unwrap();
    for (pid, name) in [
        (1, "secret-tool"),
        (2, "python3"),
        (3, "claude"),
        (4, "git"),
    ] {
        process(host.path(), pid, name, 0, 1);
    }
    let first = reading(host.path(), 100, 0, 1, "");
    for (pid, name) in [
        (1, "secret-tool"),
        (2, "python3"),
        (3, "claude"),
        (4, "git"),
    ] {
        process(host.path(), pid, name, 1_000, 1);
        let arguments = "secret-tool\0--secret-argument\0";
        fs::write(host.path().join(pid.to_string()).join("cmdline"), arguments).unwrap();
    }
    let load = rates(Some(&first), &reading(host.path(), 110, 4_000, 2, ""));
    let groups: Vec<String> = load.cpu_cores.unwrap().into_keys().collect();
    assert_eq!(groups, ["agent", "git", "other", "python", "unattributed"]);
    for reading in [&first, &reading(host.path(), 120, 4_000, 3, "")] {
        let sent = serde_json::to_string(reading).unwrap();
        assert!(!sent.contains("secret"), "{sent}");
    }
}

/// Unreadable rows, hidden processes and a missing total counter mark the processor figures.
#[test]
fn incomplete_cpu_coverage_is_marked() {
    let host = tempfile::tempdir().unwrap();
    process(host.path(), 1, "systemd", 0, 1);
    process(host.path(), 10, "rustc", 100, 500);
    let whole = reading(host.path(), 1000, 1000, 50, "");
    let mark = |now: &Counters| {
        let rates = rates(Some(&whole), now);
        serde_json::to_value(rates).unwrap()["cpu_partial"].clone()
    };
    let again = |uptime| reading(host.path(), uptime, 2000, 60, "");
    assert!(mark(&again(1060)).is_null());
    // A row that cannot be read: here its stat is a folder.
    fs::create_dir_all(host.path().join("11/stat")).unwrap();
    assert!(mark(&again(1120)).is_string());
    fs::remove_dir_all(host.path().join("11")).unwrap();
    // A process that ended between the listing and the read is not missing.
    fs::create_dir_all(host.path().join("12")).unwrap();
    assert!(mark(&again(1180)).is_null());
    // A `/proc` that shows no process 1 hides other users' processes.
    fs::remove_dir_all(host.path().join("1")).unwrap();
    assert!(mark(&again(1240)).is_string());
    process(host.path(), 1, "systemd", 0, 1);
    // No total processor counter.
    let mut blind = again(1300);
    blind.busy_ticks = None;
    assert!(mark(&blind).is_string());
}

/// Restarts are asked for exactly the configured units.
#[test]
fn only_exact_unit_names_are_configured() {
    let [user, system] = configured_units(
        "version = 1\nsystemd_user_units = [\"poller.service\"]\nwindows_process_channel = \"off\"\n",
    )
    .unwrap();
    assert_eq!((user, system), (vec!["poller.service".to_owned()], vec![]));
    assert_eq!(
        configured_units("version = 1\n").unwrap(),
        [Vec::<String>::new(), Vec::new()]
    );
    for refused in [
        "version = 2\n",
        "version = 1\nsystemd_user_units = [\"*.service\"]\n",
        "version = 1\nsystemd_system_units = [\"a.service\", \"a.service\"]\n",
        "version = 1\nsystemd_user_units = [\"--all\"]\n",
        "version = 1\nunits = []\n",
        "version = 1\nwindows_process_channel = \"all\"\n",
    ] {
        assert!(configured_units(refused).is_err(), "{refused}");
    }
}
