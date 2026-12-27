use super::{read, Size};
use serde_json::{json, Value};
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const GIB: u64 = 1 << 30;

fn size(total: u64, used: u64, avail: u64) -> Size {
    Size {
        total: total * GIB,
        free: (total - used) * GIB,
        available: avail * GIB,
    }
}

fn rows(
    mounts: &str,
    watched: &[&str],
    sizes: impl Fn(&Path) -> io::Result<Size> + Send + Sync + 'static,
) -> Vec<Value> {
    let watched: Vec<PathBuf> = watched.iter().map(PathBuf::from).collect();
    let until = Instant::now() + Duration::from_millis(500);
    read(mounts, || watched, until, Arc::new(sizes))
}

fn row(name: &str, used: f64, free: f64, total: f64, watched: bool) -> Value {
    json!({"name":name,"used_gb":used,"free_gb":free,"total_gb":total,
        "watched":watched,"reason":null})
}

const FIVE: &str = "/dev/sdd / ext4 rw 0 0
C:\\134 /mnt/c 9p rw,aname=drvfs;path=C:\\;uid=1000 0 0
D:\\134 /mnt/d 9p rw,aname=drvfs;path=D:\\;uid=1000 0 0
/dev/sde /mnt/data\\040one xfs rw 0 0
server:/share /mnt/nas nfs4 rw 0 0
";

#[test]
fn five_disks_give_five_rows_and_the_watched_one_is_marked() {
    let found = rows(FIVE, &["/mnt/data one/trees"], |at| {
        Ok(match at.to_str().unwrap() {
            "/" => size(1000, 400, 550),
            "/mnt/c" => size(476, 400, 76),
            _ => size(100, 1, 99),
        })
    });
    assert_eq!(
        found,
        [
            row("/", 400.0, 550.0, 1000.0, false),
            row("C:", 400.0, 76.0, 476.0, false),
            row("D:", 1.0, 99.0, 100.0, false),
            row("/mnt/data one", 1.0, 99.0, 100.0, true),
            row("/mnt/nas", 1.0, 99.0, 100.0, false),
        ]
    );
}

/// A mount whose basename repeats the current account gets the same label as its home.
#[test]
fn a_disk_name_also_masks_a_deep_account_name() {
    let mounts =
        "/dev/sda /work/deep/example-user ext4 rw 0 0\n/dev/sdb /work/deep/output ext4 rw 0 0\n";
    let found = rows(mounts, &[], |_| Ok(size(10, 0, 10)));
    assert_eq!(found[0]["name"], "home");
    assert_eq!(found[1]["name"], "/work/deep/output");
}

/// Data mounts keep their distinguishing names under nested media directories.
#[test]
fn nested_data_mounts_keep_their_names() {
    let mounts =
        "/dev/sda /mnt/media/films ext4 rw 0 0\n/dev/sdb /srv/volumes/media/data ext4 rw 0 0\n";
    let found = rows(mounts, &[], |_| Ok(size(10, 0, 10)));
    assert_eq!(found[0]["name"], "films");
    assert_eq!(found[1]["name"], "data");
}

/// Nested home roots mask account folders and preserve deeper data volume labels.
#[test]
fn nested_home_mounts_mask_account_folders() {
    for root in ["/srv", "/export", "/var"] {
        let account = [root, "home", "fixture-account"].join("/");
        let mounts =
            format!("/dev/sda {account} ext4 rw 0 0\n/dev/sdb {account}/archive ext4 rw 0 0\n");
        let found = rows(&mounts, &[], |_| Ok(size(10, 0, 10)));
        assert_eq!(found[0]["name"], "home", "{root}");
        assert_eq!(found[1]["name"], "archive", "{root}");
    }
}

#[test]
fn temporary_system_and_repeated_mounts_are_left_out() {
    let mounts = "rootfs /init rootfs rw 0 0
none /usr/lib/modules overlay rw 0 0
drivers /usr/lib/wsl/drivers 9p ro,aname=drivers 0 0
tmpfs /run tmpfs rw 0 0
snapfuse /snap/core/1 fuse.snapfuse ro 0 0
/dev/loop0 /snap/core22/2 squashfs ro 0 0
/dev/sdd /mnt/wslg/distro ext4 ro 0 0
/dev/sdd / ext4 rw 0 0
/dev/sdd /var/lib/docker ext4 rw 0 0
/dev/sda1 /boot/efi vfat rw 0 0
/dev/sda2 /boot ext4 rw 0 0
/dev/loop1 /mnt/headers ext4 ro 0 0
/dev/loop2 /mnt/plangraph-work ext4 rw 0 0
/dev/sdg /tmp ext4 rw 0 0
E:\\134 /mnt/e 9p rw,aname=drvfs;path=E:\\ 0 0
";
    let found = rows(mounts, &[], |at| {
        // The kernel headers and the small drive are below a gigabyte.
        let small = at == Path::new("/mnt/headers") || at == Path::new("/mnt/e");
        Ok(if small {
            Size {
                total: 97 << 20,
                free: 0,
                available: 0,
            }
        } else {
            size(100, 10, 90)
        })
    });
    let names: Vec<_> = found
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["/", "/mnt/plangraph-work"]);
}

#[test]
fn a_disk_that_cannot_be_read_says_so_and_hides_no_other() {
    let mounts = "/dev/sda / ext4 rw 0 0
/dev/sdb /mnt/denied ext4 rw 0 0
/dev/sdc /mnt/hung ext4 rw 0 0
";
    let found = rows(mounts, &[], |at| match at.to_str().unwrap() {
        "/mnt/denied" => Err(io::ErrorKind::PermissionDenied.into()),
        "/mnt/hung" => {
            std::thread::sleep(Duration::from_secs(60));
            Ok(size(1, 0, 1))
        }
        _ => Ok(size(100, 10, 90)),
    });
    let unread = |name: &str, reason: &str| {
        json!({"name":name,"used_gb":null,"free_gb":null,"total_gb":null,
            "watched":false,"reason":reason})
    };
    assert_eq!(
        found,
        [
            row("/", 10.0, 90.0, 100.0, false),
            unread("/mnt/denied", "denied"),
            unread("/mnt/hung", "timeout"),
        ]
    );
}

#[test]
fn a_mount_in_a_home_is_named_without_its_path() {
    // A made home: a test source holds no path below the homes of a computer.
    let home = ["/home", "user"].join("/");
    let mounts = format!(
        "/dev/sda {home}/big ext4 rw 0 0
/dev/sdb /media/user/stick vfat rw 0 0
/dev/sdc /run/media/user/card ext4 rw 0 0
"
    );
    let found = rows(&mounts, &[], |_| Ok(size(100, 10, 90)));
    let names: Vec<_> = found
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["big", "stick", "card"]);
}

#[test]
fn a_disk_is_watched_at_whichever_of_its_mounts_admission_writes() {
    let mounts = "/dev/sdb /mnt/data ext4 rw 0 0
/dev/sdb /srv/work/data ext4 rw 0 0
/dev/sda / ext4 rw 0 0
";
    let found = rows(mounts, &["/srv/work/data/trees"], |_| Ok(size(100, 10, 90)));
    assert_eq!(
        found,
        [
            row("/mnt/data", 10.0, 90.0, 100.0, true),
            row("/", 10.0, 90.0, 100.0, false),
        ]
    );
}

#[test]
fn a_disk_mounted_as_a_home_is_not_named_after_its_user() {
    let under = |root: &str, rest: &str| format!("{}/{rest}", ["/", root].concat());
    let mounts = format!(
        "/dev/sda {} ext4 rw 0 0
/dev/sdb {} ext4 rw 0 0
/dev/sdc {} vfat rw 0 0
/dev/sdd {} ext4 rw 0 0
",
        under("home", "carol"),
        under("home", "dave"),
        under("media", "carol"),
        under("home", "erin/erin"),
    );
    let found = rows(&mounts, &[], |_| Ok(size(100, 10, 90)));
    let names: Vec<_> = found
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["home", "home 2", "media", "home 3"]);
}
