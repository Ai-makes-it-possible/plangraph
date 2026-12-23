//! Refusals and records: each case leaves the host as it was, or says nothing it may not.
use super::*;

const ENV: &str = "/users/fleet/.config/plangraph/plangraph.env";

fn mounted(fake: &mut Fake, source: &str) {
    std::fs::create_dir_all(fake.path(WORK)).unwrap();
    fake.owners.insert(WORK.into(), FLEET);
    fake.mounts.insert(WORK.into(), (source.into(), "d".into()));
}

fn image(fake: &mut Fake) {
    fake.write(IMAGE, "uuid=1111-aaaa\nowner=1000\n");
}

#[test]
fn free_space_is_compared_in_bytes() {
    let mut fake = Fake::new();
    mounted(&mut fake, "/dev/sdd");
    fake.free_bytes = (20 << 30) - (1 << 29);
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("19 GB free"), "{out}");
    fake.free_bytes = 20 << 30;
    assert_eq!(disk(&mut fake, "apply", &[]).0, 0);
}

#[test]
fn files_under_the_unmounted_root_are_never_mounted_over() {
    let mut fake = Fake::new();
    image(&mut fake);
    fake.write(&format!("{IMAGE}.uuid"), "1111-aaaa\n");
    let row = format!("{IMAGE} {WORK} ext4 loop,nofail 0 2\n");
    fake.write("/etc/fstab", &row);
    fake.write(&format!("{WORK}/left-behind"), "x");
    for verb in ["check", "apply"] {
        let (code, out) = disk(&mut fake, verb, &[]);
        assert_eq!(code, 2, "{out}");
        assert!(out.contains(WORK) && out.contains("holds files"), "{out}");
    }
    assert!(fake.changes.is_empty() && fake.mounts.is_empty());
}

#[test]
fn the_mounted_source_is_the_source_of_the_row() {
    let by_uuid = "/dev/disk/by-uuid/u1";
    for source in ["UUID=u1", by_uuid, "/dev/sdb"] {
        let mut fake = Fake::new();
        fake.write("/dev/sdb", "");
        std::fs::create_dir_all(fake.path("/dev/disk/by-uuid")).unwrap();
        std::os::unix::fs::symlink(fake.path("/dev/sdb"), fake.path(by_uuid)).unwrap();
        fake.devices.insert("u1".into(), "/dev/sdb".into());
        fake.write("/etc/fstab", &format!("{source} {WORK} ext4 nofail 0 2\n"));
        mounted(&mut fake, "/dev/sdb");
        let (code, out) = disk(&mut fake, "apply", &[]);
        assert_eq!(code, 0, "{source} {out}");

        fake.mounts.get_mut(WORK).unwrap().0 = "/dev/sdc".into();
        let (code, out) = disk(&mut fake, "check", &[]);
        assert_eq!(code, 2, "{source} {out}");
        assert!(out.contains("/dev/sdc") && out.contains(source), "{out}");
    }
}

#[test]
fn a_mounted_image_without_a_record_is_used_only_when_named() {
    let mut fake = Fake::new();
    image(&mut fake);
    let row = format!("{IMAGE} {WORK} ext4 loop,nofail 0 2\n");
    fake.write("/etc/fstab", &row);
    std::fs::create_dir_all(fake.path(WORK)).unwrap();
    assert!(fake.attach(IMAGE, WORK));
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains(&format!("--work-root {WORK}")), "{out}");
    assert!(fake.changes.is_empty());

    let (code, out) = disk(&mut fake, "apply", &["--work-root", WORK]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(fake.read("/etc/fstab"), row);
    assert!(!fake.path(&format!("{IMAGE}.uuid")).exists());
    assert_eq!(fake.count("mkfs") + fake.count("mount /"), 0);
}

#[test]
fn a_row_with_a_parent_step_cannot_be_judged() {
    let mut fake = Fake::new();
    let table = "# t\ns /mnt/../mnt/plangraph-work ext4 nofail 0 2\n";
    fake.write("/etc/fstab", table);
    for verb in ["check", "apply"] {
        let (code, out) = disk(&mut fake, verb, &[]);
        assert_eq!(code, 2, "{out}");
        assert!(out.contains("row 2"), "{out}");
    }
    assert!(fake.changes.is_empty() && !fake.path(IMAGE).exists());
}

#[test]
fn an_address_with_more_than_a_place_is_refused_unprinted() {
    for url in ["http://k:1?name=zanzibar", "http://k:1/#zanzibar", "u"] {
        let mut fake = Fake::new();
        fake.write(ENV, &format!("PG_URL={url}\n"));
        let (code, out) = fake.run("check", &["--only", "priority"]);
        assert_eq!(code, 1, "{url} {out}");
        assert!(out.contains("PG_URL"), "{out}");
        assert!(!out.contains("zanzibar"), "{out}");
        assert!(fake.raw.iter().all(|c| !c.contains("zanzibar")));
    }
    let mut fake = Fake::new();
    for (url, code) in [("https://[localhost]/r", 2), ("https://[::1]:443/r", 0)] {
        assert_eq!(fake.run("plan", &["--repo", url]).0, code, "{url}");
    }
}

#[test]
fn the_log_keeps_no_foreign_drop_in_line() {
    let mut fake = Fake::new().wsl();
    let foreign = "Environment=NOTE=zanzibar\nExecStartPre=/bin/zanzibar --x=1\n";
    fake.write(DROP_IN, &format!("[Slice]\nCPUWeight=80\n{foreign}"));
    fake.write(SERVICE, &format!("[Service]\n{foreign}"));
    let (code, out) = fake.run("apply", &["--only", "priority,trim"]);
    assert_eq!(code, 0, "{out}");
    let log = fake.read(LOG);
    assert!(!log.contains("zanzibar"), "{log}");
    assert!(
        log.contains(&format!("{DROP_IN} held [CPUWeight=80]")),
        "{log}"
    );
    assert!(log.contains(SERVICE), "{log}");
    assert_eq!(mode(&fake, LOG), 0o600);
}

#[test]
fn an_unreadable_drop_in_is_missing_in_check_and_fails_apply() {
    for (step, path) in [("priority", DROP_IN), ("trim", SERVICE)] {
        let mut fake = Fake::new().wsl();
        std::fs::create_dir_all(fake.path(path)).unwrap();
        fake.write("/users/fleet/.profile", "umask 022\n");
        fake.write("/users/fleet/.bashrc", "umask 022\n");
        if step == "trim" {
            let clear = "[Unit]\nConditionVirtualization=\n";
            let timer = format!("{clear}[Timer]\nOnCalendar=\nOnCalendar=daily\n");
            fake.write(TIMER, &timer);
            fake.loaded.insert("fstrim.timer".into(), timer);
        }
        let (code, out) = fake.run("check", &["--only", step]);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains(" missing ") && out.contains(path), "{out}");
        assert_eq!(fake.run("apply", &["--only", step]).0, 2);
    }
}

#[test]
fn a_probe_without_an_answer_stops_the_step() {
    for (step, probe, killed) in [
        ("trim", "is-active", true),
        ("trim", "is-enabled", false),
        ("linger", "show-user", true),
    ] {
        let mut fake = Fake::new().wsl();
        if killed {
            fake.killed.push(probe.into());
        } else {
            fake.fail.push(probe.into());
        }
        let (code, out) = fake.run("apply", &["--only", step]);
        assert_eq!(code, 2, "{probe} {out}");
        assert!(!fake.read(LOG).contains(" undo "), "{probe}");
        assert!(fake.changes.is_empty(), "{:?}", fake.changes);
        assert!(!fake.path(TIMER).exists());
    }
}

#[test]
fn a_report_that_cannot_be_written_is_an_error() {
    struct Full;
    impl std::io::Write for Full {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::StorageFull.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut fake = Fake::new();
    for json in [&[][..], &["--json"]] {
        let mut args = ["plan", "--host", "h1", "--user", "fleet"].to_vec();
        args.extend(json);
        let args: Vec<String> = args.into_iter().map(String::from).collect();
        assert_eq!(host_setup::run(&args, &mut fake, &mut Full), 2);
    }
}

#[test]
fn a_second_apply_is_refused_while_one_runs() {
    let mut fake = Fake::new();
    std::fs::create_dir_all(fake.path("/etc/plangraph")).unwrap();
    let held = plangraph_cli::atomic::lock(&fake.path(SAVED)).unwrap();
    let (code, out) = fake.run("apply", &["--only", "linger"]);
    assert_eq!(code, 2, "{out}");
    assert!(fake.changes.is_empty() && !fake.path(SAVED).exists());
    drop(held);
    assert_eq!(fake.run("apply", &["--only", "linger"]).0, 0);
}
