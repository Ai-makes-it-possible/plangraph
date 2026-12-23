//! Work disk fakes and the cases beyond the one the plan names.
use super::*;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;

pub fn mode(fake: &Fake, path: &str) -> u32 {
    let meta = std::fs::metadata(fake.path(path)).unwrap();
    meta.permissions().mode() & 0o777
}

pub fn disk(fake: &mut Fake, verb: &str, rest: &[&str]) -> (i32, String) {
    fake.run(verb, &[&["--only", "workdisk"][..], rest].concat())
}

impl Fake {
    /// What `mkfs` wrote at the start of an image: its UUID and the owner of its root.
    fn superblock(&self, image: &str) -> Option<(String, u32)> {
        let mut start = [0; 64];
        let mut file = std::fs::File::open(self.path(image)).ok()?;
        let length = file.read(&mut start).ok()?;
        let text = String::from_utf8_lossy(&start[..length]).into_owned();
        let mut lines = text.lines();
        let uuid = lines.next()?.strip_prefix("uuid=")?.to_string();
        let owner = lines.next()?.strip_prefix("owner=")?.parse().ok()?;
        Some((uuid, owner))
    }

    /// Mount an image on a folder, as the kernel would after `mount TARGET`.
    pub fn attach(&mut self, image: &str, target: &str) -> bool {
        let Some((uuid, owner)) = self.superblock(image) else {
            return false;
        };
        self.loops.insert("/dev/loop0".into(), image.into());
        self.mounts
            .insert(target.into(), ("/dev/loop0".into(), uuid));
        self.owners.insert(target.into(), owner);
        true
    }

    pub(super) fn disk(&mut self, argv: &[&str]) -> (i32, String) {
        let args = &argv[1..];
        let last = args.last().copied().unwrap_or("");
        match argv[0] {
            "findmnt" if args.contains(&"--fstab") => {
                let table = self.read("/etc/fstab");
                let row = table
                    .lines()
                    .map(|l| l.split_whitespace().collect::<Vec<_>>())
                    .find(|f| f.get(1).is_some_and(|t| Path::new(t) == Path::new(last)));
                let Some(source) = row.map(|f| f[0].to_string()) else {
                    return (1, String::new());
                };
                let uuid = source.strip_prefix("UUID=");
                let device = uuid.and_then(|u| self.devices.get(u));
                (0, device.cloned().unwrap_or(source))
            }
            "findmnt" => match self.mounts.get(last) {
                Some((source, _)) if args.contains(&"SOURCE") => (0, source.clone()),
                Some((_, uuid)) if args.contains(&"UUID") => (0, uuid.clone()),
                Some(_) => panic!("findmnt column {args:?}"),
                None => (1, String::new()),
            },
            "losetup" => (0, self.loops.get(last).cloned().unwrap_or_default()),
            "blkid" if args.contains(&"TYPE") => (0, self.image_type.clone()),
            "blkid" => match self.superblock(last) {
                Some((uuid, _)) if self.uuid_reads > 0 => {
                    self.uuid_reads -= 1;
                    (0, uuid)
                }
                _ => (2, String::new()),
            },
            "df" => {
                let image = ["/var/lib", "/mnt/c"].contains(&last);
                let free = if image { 400 << 30 } else { self.free_bytes };
                // `df` rounds up to the unit it is asked for.
                let unit: u64 = if args.contains(&"-B1G") { 1 << 30 } else { 1 };
                let size = (500_u64 << 30).div_ceil(unit);
                (
                    0,
                    format!("Blocks Avail\n {size} {}\n", free.div_ceil(unit)),
                )
            }
            "mkfs.ext4" => {
                let owner = args
                    .iter()
                    .find_map(|a| a.strip_prefix("root_owner="))
                    .and_then(|pair| pair.split(':').next())
                    .unwrap_or("0");
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .open(self.path(last))
                    .unwrap();
                write!(file, "uuid={}\nowner={owner}\n", self.uuid).unwrap();
                (0, String::new())
            }
            "mount" => {
                let table = self.read("/etc/fstab");
                let row = table
                    .lines()
                    .map(|l| l.split_whitespace().collect::<Vec<_>>())
                    .find(|f| f.get(1).is_some_and(|t| Path::new(t) == Path::new(last)));
                let source = row.map(|f| f[0].to_string()).unwrap_or_default();
                let mounted = self.attach(&source, last);
                (if mounted { 0 } else { 32 }, String::new())
            }
            other => panic!("unexpected disk program {other}"),
        }
    }
}

fn record() -> String {
    format!("{IMAGE}.uuid")
}

fn row() -> String {
    format!("{IMAGE} {WORK} ext4 loop,nofail 0 2\n")
}

/// A fake with the installer's image already made and unmounted again.
fn with_image() -> Fake {
    let mut fake = Fake::new();
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 0, "{out}");
    fake.mounts.clear();
    fake.loops.clear();
    fake.changes.clear();
    fake
}

/// A folder that somebody already made, owned by `owner`.
fn folder(fake: &mut Fake, path: &str, owner: u32) {
    std::fs::create_dir_all(fake.path(path)).unwrap();
    fake.owners.insert(path.into(), owner);
}

#[test]
fn the_recorded_uuid_is_checked_before_every_use() {
    // Mounted already: another file system under the image's name is refused.
    let mut fake = with_image();
    assert!(fake.attach(IMAGE, WORK));
    assert_eq!(disk(&mut fake, "check", &[]).0, 0);
    fake.mounts.get_mut(WORK).unwrap().1 = "9999-ffff".into();
    let (code, out) = disk(&mut fake, "check", &[]);
    assert_eq!(code, 2, "{out}");
    assert_eq!(disk(&mut fake, "apply", &[]).0, 2);
    assert!(fake.changes.is_empty());

    // Unmounted: a missing record or another UUID keeps the image off the work root.
    for spoil in [None, Some("9999-ffff\n")] {
        let mut fake = with_image();
        match spoil {
            Some(text) => fake.write(&record(), text),
            None => std::fs::remove_file(fake.path(&record())).unwrap(),
        }
        let (code, out) = disk(&mut fake, "apply", &[]);
        assert_eq!(code, 2, "{out}");
        assert!(fake.mounts.is_empty());
        assert_eq!(fake.count("mkfs"), 1);
    }
}

#[test]
fn the_image_uuid_is_read_once_and_recorded_only_when_read() {
    let mut fake = Fake::new();
    fake.uuid_reads = 1;
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(fake.read(&record()), "1111-aaaa\n");
    assert_eq!(fake.count("blkid -p -s UUID"), 1);

    let mut blind = Fake::new();
    blind.uuid_reads = 0;
    assert_eq!(disk(&mut blind, "apply", &[]).0, 2);
    assert!(!blind.path(&record()).exists() && !blind.path(IMAGE).exists());
    assert_eq!(blind.read("/etc/fstab"), "# table\n");
}

#[test]
fn an_existing_file_system_is_checked_and_only_new_folders_are_made() {
    let mut fake = Fake::new();
    folder(&mut fake, WORK, FLEET);
    fake.mounts
        .insert(WORK.into(), ("/dev/sdd".into(), "d".into()));
    folder(&mut fake, &format!("{WORK}/plangraph"), FLEET);
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 0, "{out}");
    for made in ["plangraph/worktrees", "plangraph/sccache"] {
        assert_eq!(mode(&fake, &format!("{WORK}/{made}")), 0o755, "{made}");
    }
    let made = fake
        .changes
        .iter()
        .find(|c| c.starts_with("mkdir"))
        .unwrap();
    assert!(!made.contains(&format!("{WORK}/plangraph ")), "{made}");
    assert_eq!(fake.owners[&format!("{WORK}/plangraph/sccache")], FLEET);
    assert_eq!(fake.count("mkfs") + fake.count("chown"), 0);
    assert_eq!(fake.read("/etc/fstab"), "# table\n");
    assert!(!fake.path(IMAGE).exists());

    // A folder of somebody else is named and left as it is.
    let theirs = format!("{WORK}/plangraph/cache");
    fake.owners.insert(theirs.clone(), 0);
    fake.changes.clear();
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains(&theirs), "{out}");
    assert!(fake.changes.is_empty());

    for (owner, free) in [(0, 100), (FLEET, 19)] {
        let mut fake = Fake::new();
        folder(&mut fake, WORK, owner);
        fake.mounts
            .insert(WORK.into(), ("/dev/sdd".into(), "d".into()));
        fake.free_bytes = free << 30;
        let named = ["--work-root", WORK];
        let (code, out) = disk(&mut fake, "apply", &named);
        assert_eq!(code, 2, "{owner} {free} {out}");
        assert!(fake.changes.is_empty());
    }
}

#[test]
fn a_folder_that_is_no_mount_point_is_refused() {
    let mut fake = Fake::new();
    folder(&mut fake, "/srv/work", FLEET);
    let named = ["--work-root", "/srv/work"];
    let (code, out) = disk(&mut fake, "apply", &named);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("not a separate filesystem"), "{out}");
    assert!(fake.changes.is_empty());

    // The same folder, mounted, is used and stays named for later runs.
    fake.mounts
        .insert("/srv/work".into(), ("/dev/sdd".into(), "d".into()));
    let (code, out) = disk(&mut fake, "apply", &named);
    assert_eq!(code, 0, "{out}");
    assert_eq!(fake.count("mkfs") + fake.count("mount /"), 0);
    assert_eq!(disk(&mut fake, "check", &[]).0, 0);

    let mut full = Fake::new();
    full.write(&format!("{WORK}/data"), "x");
    let (code, out) = disk(&mut full, "apply", &[]);
    assert_eq!(code, 2, "{out}");
    assert!(full.changes.is_empty());

    // Nothing is there under a named path: the image is made and mounted on it.
    let mut fresh = Fake::new();
    let (code, out) = disk(&mut fresh, "apply", &["--work-root", "/srv/new"]);
    assert_eq!(code, 0, "{out}");
    assert!(fresh.mounts.contains_key("/srv/new"));
}

#[test]
fn another_mount_and_another_row_are_left_alone() {
    // Another image on the work folder is not the installer's, whatever its options.
    let mut fake = Fake::new();
    let row_text = format!("{IMAGE} {WORK} ext4 loop,nofail,discard 0 2\n");
    fake.write("/etc/fstab", &row_text);
    fake.loops
        .insert("/dev/loop7".into(), "/var/lib/other.img".into());
    fake.mounts
        .insert(WORK.into(), ("/dev/loop7".into(), "other".into()));
    let (code, out) = disk(&mut fake, "check", &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("/dev/loop7") && out.contains(IMAGE), "{out}");
    assert_eq!(disk(&mut fake, "apply", &[]).0, 2);
    assert!(fake.changes.is_empty());
    assert_eq!(fake.read("/etc/fstab"), row_text);

    // A row with another source is never mounted by this command.
    let mut fake = Fake::new();
    fake.write("/etc/fstab", &format!("UUID=u9 {WORK} ext4 nofail 0 2\n"));
    assert_eq!(disk(&mut fake, "apply", &[]).0, 3);
    assert!(fake.changes.is_empty() && !fake.path(IMAGE).exists());

    // A spelling of the same mount point is the same row.
    let mut fake = with_image();
    // The folders the image held are not below its empty mount point.
    std::fs::remove_dir_all(fake.path(WORK)).unwrap();
    std::fs::create_dir(fake.path(WORK)).unwrap();
    let spelled = row().replace(WORK, "/mnt//plangraph-work/");
    fake.write("/etc/fstab", &spelled);
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(fake.read("/etc/fstab"), spelled);

    assert_eq!(
        disk(&mut fake, "apply", &["--work-device", "/dev/sdb"]).0,
        2
    );
}
