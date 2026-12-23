//! Work disk fakes, helpers and the cases beyond the one the plan names.
use super::*;
use std::os::unix::fs::PermissionsExt;

pub fn mode(fake: &Fake, path: &str) -> u32 {
    let meta = std::fs::metadata(fake.path(path)).unwrap();
    meta.permissions().mode() & 0o777
}

pub const DISK: [&str; 2] = ["--only", "workdisk"];

pub fn disk(fake: &mut Fake, verb: &str, rest: &[&str]) -> (i32, String) {
    fake.run(verb, &[&DISK[..], rest].concat())
}

pub fn device(fake: &mut Fake, fstype: &str, uuid: &str, mount: &str) {
    let device = Device {
        fstype: fstype.into(),
        uuid: uuid.into(),
        table: String::new(),
        lines: vec![mount.into()],
    };
    fake.devices.insert("/dev/sdb".into(), device);
}

impl Fake {
    pub(super) fn mount(&mut self, target: &str) -> (i32, String) {
        let table = self.read("/etc/fstab");
        let row = table
            .lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>())
            .find(|f| f.get(1) == Some(&target));
        let Some(source) = row.map(|f| f[0].to_string()) else {
            return (32, String::new());
        };
        if let Some(uuid) = source.strip_prefix("UUID=") {
            let Some(device) = self.devices.iter().find(|(_, d)| d.uuid == uuid) else {
                return (32, String::new());
            };
            let mounted = (device.0.clone(), uuid.to_string());
            self.mounts.insert(target.into(), mounted);
        } else {
            self.loops.insert("/dev/loop0".into(), source);
            self.mounts
                .insert(target.into(), ("/dev/loop0".into(), "image".into()));
        }
        (0, String::new())
    }

    pub(super) fn blkid(&mut self, args: &[&str]) -> (i32, String) {
        let target = *args.last().unwrap();
        if args[0] == "-U" {
            return match self.devices.iter().find(|(_, d)| d.uuid == target) {
                Some((name, _)) => (0, name.clone()),
                None => (2, String::new()),
            };
        }
        if args.contains(&"export") {
            let d = &self.devices[target];
            let mut text = String::new();
            for (key, value) in [("TYPE", &d.fstype), ("UUID", &d.uuid), ("PTTYPE", &d.table)] {
                if !value.is_empty() {
                    text.push_str(&format!("{key}={value}\n"));
                }
            }
            return (if text.is_empty() { 2 } else { 0 }, text);
        }
        if args.contains(&"TYPE") {
            return (0, self.image_type.clone());
        }
        if self.uuids.is_empty() {
            return (2, String::new());
        }
        let uuid = self.uuids.remove(0);
        if let Some(device) = self.devices.get_mut(target) {
            device.uuid = uuid.clone();
        }
        (0, uuid)
    }
}

#[test]
fn a_device_is_formatted_only_after_its_typed_phrase() {
    let named = ["--work-device", "/dev/sdb"];
    for typed in [None, Some("yes"), Some("yes format /dev/sdc")] {
        let mut fake = Fake::new();
        device(&mut fake, "ntfs", "", "");
        fake.lines.extend(typed.map(String::from));
        assert_eq!(disk(&mut fake, "apply", &named).0, 2);
        assert_eq!(fake.count("mkfs"), 0);
    }
    for mount in ["/data", "/", "[SWAP]"] {
        let mut fake = Fake::new();
        device(&mut fake, "ext4", "u1", mount);
        fake.lines.push("yes format /dev/sdb".into());
        assert_eq!(disk(&mut fake, "apply", &named).0, 2);
        assert_eq!(fake.count("mkfs") + fake.count("mount /"), 0);
    }
    let mut parts = Fake::new();
    device(&mut parts, "", "", "");
    parts
        .devices
        .get_mut("/dev/sdb")
        .unwrap()
        .lines
        .push(String::new());
    parts.lines.push("yes format /dev/sdb".into());
    assert_eq!(disk(&mut parts, "apply", &named).0, 2);
    assert_eq!(parts.count("mkfs"), 0);

    let mut fake = Fake::new();
    device(&mut fake, "", "", "");
    fake.lines.push("yes format /dev/sdb".into());
    let (code, out) = disk(&mut fake, "apply", &named);
    assert_eq!(code, 0, "{out}");
    assert_eq!(fake.count("mkfs.ext4 -q -F /dev/sdb"), 1);
    let row = format!("UUID=1111-aaaa {WORK} ext4 nofail 0 2");
    assert!(fake.read("/etc/fstab").contains(&row));
    assert!(fake
        .read(SAVED)
        .contains("work_device = \"UUID=1111-aaaa\""));

    // The UUID the step read is kept: a udev cache that lags behind the format changes nothing.
    let mut stale = Fake::new();
    device(&mut stale, "", "", "");
    stale.stale_udev = true;
    stale.lines.push("yes format /dev/sdb".into());
    let (code, out) = disk(&mut stale, "apply", &named);
    assert_eq!((code, stale.count("blkid -p -s UUID")), (0, 1), "{out}");

    // A later run without the flag keeps the saved device and makes no image.
    fake.mounts.clear();
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 0, "{out}");
    assert!(!fake.path(IMAGE).exists());
    assert_eq!(fake.count("mkfs"), 1);

    // An ext4 device is used as it is.
    let mut used = Fake::new();
    device(&mut used, "ext4", "u2", "");
    assert_eq!(disk(&mut used, "apply", &named).0, 0);
    assert_eq!(used.count("mkfs"), 0);
}

#[test]
fn an_existing_disk_is_kept_and_another_one_is_never_replaced() {
    // A hand-made row without saved values is accepted and its device source saved.
    let mut fake = Fake::new();
    device(&mut fake, "ext4", "u3", "");
    fake.write("/etc/fstab", &format!("UUID=u3 {WORK} ext4 nofail 0 2\n"));
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 0, "{out}");
    assert!(fake.read(SAVED).contains("work_device = \"UUID=u3\""));
    assert!(!fake.path(IMAGE).exists());
    device(&mut fake, "ext4", "u4", "");
    fake.mounts
        .insert(WORK.into(), ("/dev/sdb".into(), "u4".into()));
    assert_eq!(disk(&mut fake, "apply", &[]).0, 3);

    // Another image on the work folder is not the installer's, whatever its options.
    let mut fake = Fake::new();
    let row = format!("{IMAGE} {WORK} ext4 loop,nofail,discard 0 2\n");
    fake.write("/etc/fstab", &row);
    fake.loops
        .insert("/dev/loop7".into(), "/var/lib/other.img".into());
    fake.mounts
        .insert(WORK.into(), ("/dev/loop7".into(), "other".into()));
    let (code, out) = disk(&mut fake, "check", &[]);
    assert_eq!(code, 3, "{out}");
    assert_eq!(disk(&mut fake, "apply", &[]).0, 3);
    assert!(fake.changes.is_empty());
    assert_eq!(fake.read("/etc/fstab"), row);

    // A mount without a row waits, except the guide's own disk under /mnt/wsl.
    let mut fake = Fake::new();
    fake.mounts
        .insert(WORK.into(), ("/dev/sdd".into(), "d".into()));
    assert_eq!(disk(&mut fake, "apply", &[]).0, 3);
    assert!(fake.changes.is_empty());
    let wsl = ["--work-root", "/mnt/wsl/work"];
    fake.mounts
        .insert("/mnt/wsl/work".into(), ("/dev/sdd".into(), "d".into()));
    assert_eq!(disk(&mut fake, "check", &wsl).0, 0);
    device(&mut fake, "ext4", "u5", "");
    let named = [&wsl[..], &["--work-device", "/dev/sdb"]].concat();
    assert_eq!(disk(&mut fake, "check", &named).0, 3);

    // A row with another source than a named device fails.
    let mut fake = Fake::new();
    device(&mut fake, "", "", "");
    fake.write("/etc/fstab", &format!("UUID=u9 {WORK} ext4 nofail 0 2\n"));
    fake.lines.push("yes format /dev/sdb".into());
    assert_eq!(
        disk(&mut fake, "apply", &["--work-device", "/dev/sdb"]).0,
        2
    );
    assert_eq!(fake.count("mkfs"), 0);

    // A source that cannot be saved as it stands is still accepted on every run.
    let mut fake = Fake::new();
    fake.write(
        "/etc/fstab",
        &format!("LABEL=a\\040b {WORK} ext4 nofail 0 2\n"),
    );
    fake.mounts
        .insert(WORK.into(), ("/dev/sdd".into(), "a\\040b".into()));
    for folder in ["", "/plangraph", "/plangraph/worktrees", "/plangraph/cache"] {
        fake.owners.insert(format!("{WORK}{folder}"), 1000);
    }
    for folder in ["/plangraph/cargo-target", "/plangraph/sccache"] {
        fake.owners.insert(format!("{WORK}{folder}"), 1000);
    }
    assert_eq!(disk(&mut fake, "apply", &[]).0, 0);
    assert_eq!(disk(&mut fake, "apply", &[]).0, 0);
    assert!(!fake.read(SAVED).contains("work_device"));

    // A hand-built host must name its work root before a second disk can be made.
    let mut fake = Fake::new();
    fake.write("/users/fleet/.config/plangraph/plangraph.env", "PG_URL=u\n");
    assert_eq!(disk(&mut fake, "apply", &[]).0, 2);
    assert!(fake.changes.is_empty() && !fake.path(SAVED).exists());
    assert_eq!(disk(&mut fake, "apply", &["--work-root", WORK]).0, 0);
}

#[test]
fn the_image_uuid_is_read_once_and_recorded_only_when_read() {
    let record = format!("{IMAGE}.uuid");
    let mut fake = Fake::new();
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(fake.read(&record), "1111-aaaa\n");
    assert_eq!(fake.count("blkid -p -s UUID"), 1);

    // An image with another file system than the recorded one is not mounted.
    fake.mounts.clear();
    fake.uuids = vec!["2222-bbbb".into()];
    assert_eq!(disk(&mut fake, "apply", &[]).0, 2);
    assert!(fake.mounts.is_empty());
    assert_eq!(fake.read(&record), "1111-aaaa\n");

    let mut blind = Fake::new();
    blind.uuids.clear();
    assert_eq!(disk(&mut blind, "apply", &[]).0, 2);
    assert!(!blind.path(&record).exists() && !blind.path(IMAGE).exists());
    assert_eq!(blind.read("/etc/fstab"), "# table\n");
}
