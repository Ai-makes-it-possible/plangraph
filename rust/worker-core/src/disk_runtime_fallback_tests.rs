use super::hygiene::{place, scan_hygiene_processes};
use crate::{disk_hygiene::HygieneInventory, proc_mounts::Mount};
use std::{
    fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{symlink, MetadataExt, PermissionsExt},
    },
    path::Path,
    time::{Duration, Instant},
};

/// A fixture proc entry: owner uid, process name, cwd, and whether its fd table is denied.
fn process(proc: &Path, pid: u32, uid: u32, comm: &str, cwd: &Path, denied: bool) {
    let dir = proc.join(pid.to_string());
    fs::create_dir_all(dir.join("fd")).unwrap();
    let stat = format!("{pid} ({comm}) S {} 789\n", "0 ".repeat(18));
    fs::write(dir.join("stat"), stat).unwrap();
    fs::write(
        dir.join("status"),
        format!("Name:\t{comm}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nCapPrm:\t0000000000000000\n"),
    )
    .unwrap();
    fs::write(dir.join("comm"), format!("{comm}\n")).unwrap();
    fs::write(dir.join("environ"), b"").unwrap();
    symlink(cwd, dir.join("cwd")).unwrap();
    if denied {
        fs::set_permissions(dir.join("fd"), fs::Permissions::from_mode(0o000)).unwrap();
    }
}

/// An exited build can retain its PID and stat entry while losing its references.
#[test]
fn exited_process_with_unreaped_pid_does_not_poison_inventory() {
    let tmp = tempfile::tempdir().unwrap();
    let proc = tmp.path().join("proc");
    let busy = tmp.path().join("busy");
    fs::create_dir(&busy).unwrap();
    process(&proc, 100, 1000, "cargo", &busy, false);
    let exited = proc.join("101");
    fs::create_dir(&exited).unwrap();
    fs::write(
        exited.join("stat"),
        format!("101 (finished build) Z{} 10\n", " 0".repeat(18)),
    )
    .unwrap();

    let read = || scan_hygiene_processes(&proc, Instant::now() + Duration::from_secs(30));
    let rows = read().unwrap();
    assert!(rows.blocks(&busy));
    assert!(!rows.blocks(&tmp.path().join("idle")));

    fs::write(
        exited.join("stat"),
        format!("101 (live build) S{} 10\n", " 0".repeat(18)),
    )
    .unwrap();
    let rows = read().unwrap();
    assert!(rows.blocks(&busy));
    assert_eq!(rows.unreadable_processes["101"], "live build");
}

#[test]
fn observable_scan_retains_readable_foreign_paths_with_denied_descriptors() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let tmp = tempfile::tempdir().unwrap();
    let busy = tmp.path().join("tree-a");
    let idle = tmp.path().join("tree-b");
    let foreign_tree = tmp.path().join("tree-c");
    for tree in [&busy, &idle, &foreign_tree] {
        fs::create_dir(tree).unwrap();
    }
    let proc = tmp.path().join("proc");
    process(&proc, 100, uid, "cargo", &busy, false);
    process(&proc, 200, uid + 1, "rustc", &foreign_tree, uid != 0);
    let rows = scan_hygiene_processes(&proc, Instant::now() + Duration::from_secs(10)).unwrap();
    assert!(rows.blocks(&busy));
    assert!(rows.blocks(&foreign_tree));
    assert!(rows.building);
    assert!(!rows.blocks(&idle));
    if uid != 0 {
        assert_eq!(rows.unreadable_processes["200"], "rustc");
    }
    // Reading a directory as a maps file fails even for a privileged test runner.
    fs::create_dir(proc.join("200/maps")).unwrap();
    fs::write(proc.join("100/comm"), "fixture").unwrap();
    let rows = scan_hygiene_processes(&proc, Instant::now() + Duration::from_secs(10)).unwrap();
    assert_eq!(rows.unreadable_processes["200"], "rustc");
    assert!(rows.building);
    assert!(rows.blocks(&foreign_tree));
    assert!(!rows.blocks(&idle));
    fs::set_permissions(proc.join("200/fd"), fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn container_references_map_through_both_mount_tables() {
    let tmp = tempfile::tempdir().unwrap();
    let host = tmp.path().canonicalize().unwrap();
    let data = host.join("data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("db"), "x").unwrap();
    let meta = fs::metadata(data.join("db")).unwrap();
    let dev = meta.dev();
    let mount = |dev, root: &Path, point: &str| Mount {
        dev,
        root: root.to_path_buf(),
        point: point.into(),
    };
    // The container sees the host's data directory at /app/data; this namespace mounts the
    // device at its root.
    let theirs = vec![
        mount(1, Path::new("/"), "/"),
        mount(dev, &data, "/app/data"),
    ];
    let ours = vec![mount(dev, Path::new("/"), "/")];
    let foreign = (theirs, ours);
    let bytes = |path: &Path| path.as_os_str().as_bytes().to_vec();
    let placed = place(Path::new("/app/data/db"), Some(&meta), Some(&foreign)).unwrap();
    assert_eq!(placed, vec![bytes(&data.join("db"))]);
    // A deleted file maps to the host path it had.
    let deleted = place(
        Path::new("/app/data/gone (deleted)"),
        Some(&meta),
        Some(&foreign),
    );
    assert_eq!(deleted.unwrap(), vec![bytes(&data.join("gone"))]);
    // The container's own filesystem is not mounted here: nothing to protect, no failure.
    let elsewhere = (foreign.0.clone(), vec![mount(dev + 1, Path::new("/"), "/")]);
    assert!(
        place(Path::new("/app/data/db"), Some(&meta), Some(&elsewhere))
            .unwrap()
            .is_empty()
    );
    // The device is mounted here but no table maps the name: the inventory is unusable.
    let unmapped = (
        foreign.0.clone(),
        vec![mount(dev, Path::new("/srv"), "/srv")],
    );
    assert!(place(Path::new("/app/data/db"), Some(&meta), Some(&unmapped)).is_err());
    // The same name in this namespace names another object: a same-namespace reference fails
    // closed as before.
    assert!(place(&host.join("data"), Some(&meta), None).is_err());
}

#[test]
fn unreadable_process_does_not_hold_exposed_or_private_idle_candidates() {
    let tmp = tempfile::tempdir().unwrap();
    let exposed = tmp.path().canonicalize().unwrap();
    fs::set_permissions(&exposed, fs::Permissions::from_mode(0o755)).unwrap();
    let private = exposed.join("private");
    let public_target = exposed.join("target");
    let private_target = private.join("target");
    fs::create_dir_all(&public_target).unwrap();
    fs::create_dir_all(&private_target).unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();

    let mut rows = HygieneInventory::default();
    rows.unreadable_processes
        .insert("1".into(), "fixture".into());
    assert!(!rows.blocks(&public_target), "no observable reference");
    assert!(!rows.blocks(&private_target), "private idle target");
    rows.cwds
        .insert(private_target.as_os_str().as_bytes().to_vec());
    assert!(
        rows.blocks(&private_target),
        "known references still protect private targets"
    );
}

#[test]
fn round2_reader_timeout_has_a_distinct_kind_and_the_next_call_can_succeed() {
    use super::hygiene::read_hygiene_processes;
    let tmp = tempfile::tempdir().unwrap();
    let reader = tmp.path().join("reader");
    let write = |script| crate::executable_test_support::write_private_executable(&reader, script);
    write("#!/bin/sh\nif [ ! -f \"$0.tried\" ]; then : > \"$0.tried\"; exec sleep 5; fi\nprintf '%s\\n' '{\"version\":1,\"cwds\":[],\"open_paths\":[],\"cargo_targets\":[]}'\n");
    let read = |timeout| read_hygiene_processes(&reader, Instant::now() + timeout);
    let timed_out = read(Duration::from_millis(400));
    assert_eq!(timed_out.unwrap_err().kind(), io::ErrorKind::TimedOut);
    let mut legacy = read(Duration::from_secs(2)).unwrap();
    assert_eq!(legacy.own_processes_complete, None);
    legacy.own_processes_complete = Some(true);
    assert_eq!(legacy, HygieneInventory::default());
    write("#!/bin/sh\nprintf '%s\\n' 'unsupported option' >&2\nexit 2\n");
    let unsupported = read(Duration::from_secs(2)).unwrap_err();
    assert_eq!(unsupported.kind(), io::ErrorKind::Other);
    assert!(unsupported
        .to_string()
        .contains("--hygiene-references failed"));
}

#[test]
fn round2_stacked_container_mounts_follow_the_visible_device() {
    let tmp = tempfile::tempdir().unwrap();
    let top = tmp.path().canonicalize().unwrap();
    let cw = top.join("cwd");
    fs::create_dir(&cw).unwrap();
    let meta = cw.metadata().unwrap();
    let dev = meta.dev();
    let theirs = vec![
        Mount {
            dev: dev + 1,
            root: "/stale".into(),
            point: "/app".into(),
        },
        Mount {
            dev,
            root: top.clone(),
            point: "/app".into(),
        },
    ];
    let ours = vec![
        Mount {
            dev: dev + 1,
            root: "/".into(),
            point: "/other".into(),
        },
        Mount {
            dev,
            root: "/".into(),
            point: "/".into(),
        },
    ];
    let foreign = (theirs, ours);
    assert_eq!(
        place(Path::new("/app/cwd"), Some(&meta), Some(&foreign)).unwrap(),
        vec![cw.into_os_string().into_encoded_bytes()]
    );
    for root in [&foreign.0[..1], &foreign.0[1..]] {
        let mut hidden = root.to_vec();
        hidden.push(Mount {
            dev: dev + 1,
            root: "/wrong".into(),
            point: "/app".into(),
        });
        assert!(place(
            Path::new("/app/cwd"),
            Some(&meta),
            Some(&(hidden, foreign.1.clone()))
        )
        .is_err());
    }
}

#[test]
fn reader_that_rejects_the_hygiene_flag_is_named_incompatible() {
    use super::hygiene::read_hygiene_processes;
    let tmp = tempfile::tempdir().unwrap();
    let reader = tmp.path().join("reader");
    crate::executable_test_support::write_private_executable(
        &reader,
        "#!/bin/sh\nprintf '%s\\n' 'usage: pg-process-cwds [--references]' >&2\nexit 1\n",
    );
    let error =
        read_hygiene_processes(&reader, Instant::now() + Duration::from_secs(2)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .starts_with("process reader incompatible:"),
        "{error}"
    );
}

/// A process with inaccessible fields does not invalidate evidence for other paths.
#[test]
fn denied_mixed_uid_and_capable_processes_are_counted() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let proc = temp.path().join("proc");
    process(&proc, 100, uid, "fixture-process", temp.path(), true);
    for status in [
        format!("Uid:\t{uid}\t0\t0\t0\nCapPrm:\t0000000000000000\n"),
        format!("Uid:\t{uid}\t{uid}\t{uid}\t{uid}\nCapPrm:\t0000000000000080\n"),
    ] {
        fs::write(proc.join("100/status"), status).unwrap();
        let rows = scan_hygiene_processes(&proc, Instant::now() + Duration::from_secs(10)).unwrap();
        assert_eq!(rows.unreadable_processes["100"], "fixture-process");
    }
}

/// A denied process owned by the hygiene user still contributes readable evidence.
#[test]
fn observable_scan_skips_and_counts_denied_own_process() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return; // Root can open the denied fixture directory.
    }
    let tmp = tempfile::tempdir().unwrap();
    let busy = tmp.path().join("busy");
    let private = tmp.path().join("private");
    fs::create_dir(&busy).unwrap();
    fs::create_dir(&private).unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
    let proc = tmp.path().join("proc");
    process(&proc, 100, uid, "gpg-agent", &busy, true);
    let result = scan_hygiene_processes(&proc, Instant::now() + Duration::from_secs(120));
    fs::remove_dir(proc.join("100/fd")).unwrap();
    let rows = result.unwrap();
    assert_eq!(rows.unreadable_processes["100"], "gpg-agent");
    assert!(rows.cwds.contains(busy.as_os_str().as_bytes()));
    assert!(rows.blocks(&busy));
    assert!(
        !rows.blocks(&private),
        "the count alone must not keep an idle private tree"
    );
}
