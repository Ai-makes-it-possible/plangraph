use super::{read_early, DriveContext, Size};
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

/// Read fixture rows without a profile or an early publication callback.
fn rows(
    mounts: &str,
    watched: &[&str],
    sizes: impl Fn(&Path) -> io::Result<Size> + Send + Sync + 'static,
) -> Vec<Value> {
    let watched: Vec<PathBuf> = watched.iter().map(PathBuf::from).collect();
    let until = Instant::now() + Duration::from_millis(500);
    read_early(
        mounts,
        Path::new("/fixture/accounts/example-user"),
        || watched,
        until,
        Arc::new(sizes),
        &|_| {},
        DriveContext {
            drives: &Vec::new,
            root: &|| None,
            wsl: false,
            exists: Path::is_dir,
        },
    )
}

fn row(name: &str, used: f64, free: f64, total: f64, watched: bool) -> Value {
    json!({"name":name,"used_gb":used,"free_gb":free,"total_gb":total,
        "limit_gb":null,"usable_free_gb":null,"backing_drive":null,"backing_unknown":false,
        "profiled":false,
        "windows_drive":matches!(name, "C:" | "D:").then_some(name),
        "watched":watched,"not_used":null,"reason":null})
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
            "limit_gb":null,"usable_free_gb":null,"backing_drive":null,"backing_unknown":false,"windows_drive":null,
            "profiled":false,
            "watched":false,"not_used":null,"reason":reason})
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

/// Limits belong to the deepest mount, including aliases, and take the maximum there.
#[test]
fn profile_disks_use_the_largest_floor_of_their_mount() {
    let found = profiled_rows(
        "/dev/sda / ext4 rw 0 0\n/dev/sdb /mnt/data xfs rw 0 0\n/dev/sdb /srv/alias xfs rw 0 0",
        &[
            ("/mnt/data", 12, None),
            ("/srv/alias/trees", 25, None),
            ("/", 10, None),
        ],
        false,
        |_| Ok(size(100, 10, 90)),
    );
    assert_eq!(found[0]["limit_gb"], 10);
    assert_eq!(found[1]["limit_gb"], 25);
    let unconfigured = rows(FIVE, &[], |_| Ok(size(100, 10, 90)));
    assert_eq!(unconfigured[0].get("limit_gb"), Some(&Value::Null));
}

/// An explicit VHDX wins over the mount name; Windows mounts and unknown guests differ.
#[test]
fn wsl_disks_keep_local_free_and_use_the_smaller_backing_free() {
    let table = format!(
        "{FIVE}/dev/sdf /mnt/pgwork-c ext4 rw 0 0\n/dev/sdg /mnt/pgworkd ext4 rw 0 0\n/dev/sdh /mnt/pgwork-e ext4 rw 0 0"
    );
    let found = profiled_rows(&table, &[("/mnt/pgwork-c", 12, Some("D"))], true, |at| {
        Ok(match at.to_str().unwrap() {
            "/mnt/c" => size(100, 80, 20),
            "/mnt/d" => size(100, 70, 30),
            "/mnt/pgworkd" => size(100, 90, 10),
            _ => size(100, 10, 90),
        })
    });
    assert_eq!(found[5]["backing_drive"], "D:");
    assert_eq!(found[5]["free_gb"], 90.0);
    assert_eq!(found[5]["usable_free_gb"], 30.0);
    assert_eq!(found[6]["backing_drive"], "D:");
    assert_eq!(found[6]["usable_free_gb"], 10.0);
    assert_eq!(found[7]["backing_drive"], "E:");
    assert_eq!(found[7]["usable_free_gb"], Value::Null);
    assert_eq!(found[2]["backing_unknown"], false);
    assert_eq!(found[0]["backing_unknown"], true);
    assert_eq!(found[0]["usable_free_gb"], Value::Null);
}

/// A drive the profile keeps out of use says why and gives no floor and no usable free space.
#[test]
fn an_excluded_drive_is_named_not_used_with_its_reason_and_no_usable_space() {
    let table = format!(
        "{FIVE}/dev/sdf /mnt/pgwork-c ext4 rw 0 0\n/dev/sdg /mnt/pgwork-excluded ext4 rw 0 0"
    );
    let found = profiled_rows(
        &table,
        &[
            ("/mnt/pgwork-c", 12, None),
            ("/mnt/pgwork-excluded", 30, None),
        ],
        false,
        |_| Ok(size(100, 70, 30)),
    );
    assert_eq!(found[5]["not_used"], Value::Null);
    assert_eq!(found[5]["limit_gb"], 12.0);
    assert_eq!(found[6]["not_used"], "kernel log shows I/O errors");
    assert_eq!(found[6]["limit_gb"], Value::Null);
}

/// A home folder contributes its floor to the VHDX-backed mount that holds it.
#[test]
fn home_folder_uses_its_holding_mounts_vhdx() {
    let table = format!("{FIVE}/dev/sdf /fixture/accounts ext4 rw 0 0");
    let found = profiled_rows(
        &table,
        &[
            ("/fixture/accounts", 12, Some("D")),
            ("$HOME/.cache", 42, None),
        ],
        true,
        |at| {
            Ok(if at == Path::new("/mnt/d") {
                size(100, 70, 30)
            } else {
                size(100, 10, 90)
            })
        },
    );
    assert_eq!(found.len(), 6);
    assert_eq!(found[5]["limit_gb"], 42);
    assert_eq!(found[5]["backing_drive"], "D:");
    assert_eq!(found[5]["usable_free_gb"], 30.0);
}

/// Missing and unread drives keep their masked names and no measured capacity or floor.
#[test]
fn profile_disks_keep_missing_and_unread_rows() {
    let found = profiled_rows(
        "/dev/sda / ext4 rw 0 0\n/dev/sdb /mnt/data xfs rw 0 0",
        &[
            ("/mnt/data", 12, None),
            ("/mnt/pgwork-e", 25, Some("E")),
            ("/media/example-user", 15, None),
            ("/mnt/offline", 20, None),
        ],
        true,
        |path| match path.to_str().unwrap() {
            "/" => Ok(size(100, 10, 90)),
            _ => Err(io::ErrorKind::PermissionDenied.into()),
        },
    );
    for (row, name, reason) in [
        (&found[1], "/mnt/data", "denied"),
        (&found[2], "/mnt/pgwork-e", "missing"),
        (&found[3], "media", "missing"),
        (&found[4], "/mnt/offline", "missing"),
    ] {
        assert_eq!(row["name"], name);
        assert_eq!(row["reason"], reason);
        for field in [
            "used_gb",
            "free_gb",
            "total_gb",
            "limit_gb",
            "usable_free_gb",
        ] {
            assert_eq!(row.get(field), Some(&Value::Null), "{name} {field}");
        }
    }
}

/// Build fixture profile rows through the collector's same mount and measurement path.
fn profiled_rows(
    table: &str,
    drives: &[(&str, u64, Option<&str>)],
    wsl: bool,
    sizes: impl Fn(&Path) -> io::Result<Size> + Send + Sync + 'static,
) -> Vec<Value> {
    use pg_worker_core::host_profile::{Drive, DriveRole, WslDisk};
    let drives: Vec<_> = drives
        .iter()
        .enumerate()
        .map(|(index, &(path, floor, letter))| Drive {
            path: path.to_owned(),
            roles: vec![DriveRole::Worktree],
            order: index as u32 + 1,
            min_free_gb: floor,
            alarm_free_gb: None,
            cleanup_free_gb: None,
            ssd: false,
            // A fixture path ending in `-excluded` is a drive the profile keeps out of use.
            exclude: path
                .ends_with("-excluded")
                .then(|| "kernel log shows I/O errors".to_owned()),
            wsl: letter.map(|letter| WslDisk {
                vhdx: format!("{letter}:\\fixture.vhdx"),
                task: "fixture".into(),
            }),
        })
        .collect();
    super::read_early(
        table,
        Path::new("/fixture/accounts/example-user"),
        Vec::new,
        Instant::now() + Duration::from_millis(500),
        Arc::new(sizes),
        &|_| {},
        super::DriveContext {
            drives: &|| drives.clone(),
            root: &|| None,
            wsl,
            exists: |path| {
                matches!(
                    path.to_str(),
                    Some(
                        "/srv/alias/trees"
                            | "/mnt/offline"
                            | "/fixture/accounts/example-user/.cache"
                    )
                )
            },
        },
    )
}

#[path = "agent_view_disks_profile_tests.rs"]
mod profile;
