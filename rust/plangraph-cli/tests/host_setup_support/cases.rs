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
    let row = format!("{IMAGE} {WORK} ext4 loop,nofail,discard 0 2\n");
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

/// The installer's image, made once and mounted by the given row.
fn mounted_by(options: &str) -> (Fake, String) {
    let mut fake = Fake::new();
    assert_eq!(disk(&mut fake, "apply", &[]).0, 0);
    let row = format!("{IMAGE} {WORK} ext4 {options} 0 2\n");
    fake.write("/etc/fstab", &format!("# t\n{row}"));
    assert!(fake.attach(IMAGE, WORK));
    fake.changes.clear();
    (fake, row)
}

#[test]
fn the_images_own_row_gets_discard_and_no_other_row_does() {
    for (old, new) in [
        ("loop,nofail", "loop,nofail,discard"),
        ("nofail,loop", "nofail,loop,discard"),
        ("loop,nodiscard,nofail", "loop,nofail,discard"),
    ] {
        let (mut fake, row) = mounted_by(old);
        let (code, out) = disk(&mut fake, "check", &[]);
        assert_eq!(code, 1, "{old} {out}");
        assert!(out.contains(&format!("ext4 {old}\"")), "{out}");
        let command = "host-setup apply --host h1 --user fleet --work-root";
        assert!(
            out.contains(&format!("{command} {WORK} --only workdisk --yes")),
            "{out}"
        );
        let (code, out) = disk(&mut fake, "apply", &[]);
        assert_eq!(code, 0, "{out}");
        let wanted = row.replace(old, new);
        assert_eq!(fake.read("/etc/fstab"), format!("# t\n{wanted}"));
        assert_eq!(fake.changes, [format!("mount -o remount,discard {WORK}")]);
        assert_eq!(disk(&mut fake, "apply", &[]).0, 0);
        assert_eq!(fake.changes.len(), 1);
    }
    // An unmounted image with the old row is mounted with the option.
    let (mut fake, _) = mounted_by("loop,nofail");
    fake.mounts.clear();
    std::fs::remove_dir_all(fake.path(WORK)).unwrap();
    std::fs::create_dir(fake.path(WORK)).unwrap();
    let (code, out) = disk(&mut fake, "check", &[]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("lacks discard"), "{out}");
    assert_eq!(disk(&mut fake, "apply", &[]).0, 0);
    assert!(fake.mount_options[WORK].ends_with("loop,nofail,discard"));

    // A computer set up by hand: no record, no saved values. The printed command works.
    let (mut fake, _) = mounted_by("loop,nofail");
    std::fs::remove_file(fake.path(&format!("{IMAGE}.uuid"))).unwrap();
    std::fs::remove_file(fake.path(SAVED)).unwrap();
    fake.write(
        "/users/fleet/.config/plangraph/plangraph.env",
        "PG_URL=http://k:1\n",
    );
    let named = ["--work-root", WORK];
    assert_eq!(disk(&mut fake, "check", &named).0, 1);
    let (code, out) = disk(&mut fake, "apply", &named);
    assert_eq!(code, 0, "{out}");
    assert!(fake.read("/etc/fstab").contains("loop,nofail,discard"));
    assert!(!fake.path(&format!("{IMAGE}.uuid")).exists());

    // A row that already has it, whatever the order, is left as it is.
    let (mut fake, row) = mounted_by("discard,loop,nofail");
    assert_eq!(disk(&mut fake, "apply", &[]).0, 0);
    assert!(fake.changes.is_empty() && fake.read("/etc/fstab").ends_with(&row));

    // A row of somebody else is never touched.
    let mut fake = Fake::new();
    let foreign = format!("/dev/sdd {WORK} ext4 nofail 0 2\n");
    fake.write("/etc/fstab", &foreign);
    mounted(&mut fake, "/dev/sdd");
    assert_eq!(disk(&mut fake, "apply", &[]).0, 0);
    assert_eq!(fake.read("/etc/fstab"), foreign);
}

#[test]
fn a_source_that_may_carry_a_login_is_not_shown() {
    let secret = "http://me:zanzibar@host/share";
    let mut fake = Fake::new();
    fake.write("/etc/fstab", &format!("{secret} {WORK} davfs nofail 0 0\n"));
    mounted(&mut fake, "//me@zanzibar/x");
    for verb in ["check", "apply"] {
        let (code, out) = disk(&mut fake, verb, &[]);
        assert_eq!(code, 2, "{out}");
        assert!(out.contains("a source that is not shown"), "{out}");
        assert!(!out.contains("zanzibar"), "{out}");
    }
    assert!(!fake.read(LOG).contains("zanzibar"));
}

#[test]
fn a_loop_image_and_a_btrfs_subvolume_are_their_row() {
    let other = "/var/lib/other.img";
    let row = |source: &str| format!("{source} {WORK} auto nofail 0 0\n");
    let mut fake = Fake::new();
    fake.write("/etc/fstab", &row(other));
    mounted(&mut fake, "/dev/loop3");
    fake.set_backing("/dev/loop3", other);
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 0, "{out}");

    let mut fake = Fake::new();
    fake.write("/etc/fstab", &row("/dev/sda2"));
    mounted(&mut fake, "/dev/sda2[/@work]");
    // Without Btrfs the brackets name a folder of the device, which is not the row.
    assert_eq!(disk(&mut fake, "check", &[]).0, 2);
    fake.fstype = "btrfs".into();
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 0, "{out}");
    fake.mounts.get_mut(WORK).unwrap().0 = "/dev/sda3[/@work]".into();
    assert_eq!(disk(&mut fake, "check", &[]).0, 2);
}

#[test]
fn a_build_folder_the_fleet_user_cannot_write_is_refused() {
    let mut fake = Fake::new();
    mounted(&mut fake, "/dev/sdd");
    assert_eq!(disk(&mut fake, "apply", &[]).0, 0);
    let target = format!("{WORK}/plangraph/cargo-target");
    fake.change_mode("555", &target);
    let (code, out) = disk(&mut fake, "check", &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("cargo-target"), "{out}");
}

#[test]
fn an_unreadable_mount_list_is_missing_in_check_and_fails_apply() {
    let mut fake = Fake::new();
    mounted(&mut fake, "/dev/sdd");
    fake.mounts_unreadable = true;
    let (code, out) = disk(&mut fake, "check", &[]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("missing the mount list"), "{out}");
    assert_eq!(disk(&mut fake, "apply", &[]).0, 2);
    assert!(fake.changes.is_empty());
}

#[test]
fn files_that_appear_while_the_image_is_made_are_not_mounted_over() {
    let mut fake = Fake::new();
    fake.mkfs_writes = Some(format!("{WORK}/late"));
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("holds files"), "{out}");
    assert!(fake.mounts.is_empty() && fake.count("mount /") == 0);
}

#[test]
fn an_address_path_may_hold_what_a_url_allows() {
    let mut fake = Fake::new();
    for url in [
        "https://h/team+ops",
        "https://h:1/a@b;c=d,(e)!$&'*",
        "https://h/%20",
    ] {
        let (code, out) = fake.run("plan", &["--repo", url]);
        assert_eq!(code, 0, "{url} {out}");
    }
    for url in [
        "https://h/a b",
        "https://h/a\tb",
        "https://h/a?b",
        "https://h/a#b",
        "https://u@h/a",
    ] {
        assert_eq!(fake.run("plan", &["--repo", url]).0, 2, "{url}");
    }
}

#[test]
fn a_saved_file_without_a_host_takes_the_given_one() {
    let mut fake = Fake::new();
    fake.write(SAVED, "shared = true\n");
    let (code, out) = fake.run("apply", &["--only", "linger"]);
    assert_eq!(code, 0, "{out}");
    let saved = fake.read(SAVED);
    assert!(
        saved.contains("host = \"h1\"") && saved.contains("shared = true"),
        "{saved}"
    );
}
