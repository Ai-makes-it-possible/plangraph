use super::*;
use crate::writer_start::{select_work_drive, Intent, Unbuilt};
use std::sync::atomic::{AtomicU64, Ordering};

mod repair;

const GB: u64 = 1_000_000_000;
const FIRST: &str = "/first";
const SECOND: &str = "/second";
const OUTER_FIRST: &str = "/windows/first.vhdx";
const OUTER_SECOND: &str = "/windows/second.vhdx";
const BINDINGS: [(&str, &str); 2] = [(FIRST, OUTER_FIRST), (SECOND, OUTER_SECOND)];

#[derive(Clone)]
struct Fixture {
    guest: [DiskSpace; 2],
    outer: [DiskSpace; 2],
    direct: bool,
    unavailable: bool,
    wrong_attachment: bool,
    changed: Option<&'static str>,
    identity: Arc<AtomicU64>,
    percent: Option<u8>,
}

impl Default for Fixture {
    /// Provide two eligible guests and independent backing paths with room for a writer.
    fn default() -> Self {
        Self {
            guest: [space(400, 1000), space(350, 1000)],
            outer: [space(300, 1000), space(250, 1000)],
            direct: false,
            unavailable: false,
            wrong_attachment: false,
            changed: None,
            identity: Arc::default(),
            percent: Some(25),
        }
    }
}

impl Volumes for Fixture {
    /// Change only the selected filesystem's identity between its two observations.
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        Ok((
            17,
            if self.changed.is_some_and(|p| path == Path::new(p)) {
                self.identity.fetch_add(1, Ordering::Relaxed)
            } else {
                1
            },
        ))
    }

    /// Read a guest using its configured mount.
    fn guest(&self, mount: &Path, _: Instant) -> io::Result<DiskSpace> {
        match mount.to_str().unwrap() {
            FIRST => Ok(self.guest[0]),
            SECOND => Ok(self.guest[1]),
            path => panic!("unexpected guest {path}"),
        }
    }

    /// Report whether this mount is directly on a Windows filesystem.
    fn direct_windows_volume(&self, _: &Path) -> io::Result<bool> {
        Ok(self.direct)
    }

    /// Resolve the exact backing file or report that it is unavailable.
    fn resolve_backing(&self, file: &Path, _: Instant) -> io::Result<PathBuf> {
        if self.unavailable {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "fixture has no backing file",
            ));
        }
        match file.to_str().unwrap() {
            r"Q:\first.vhdx" => Ok(OUTER_FIRST.into()),
            r"Q:\second.vhdx" => Ok(OUTER_SECOND.into()),
            _ => Ok(file.to_owned()),
        }
    }

    /// A guest can keep its mount path while the attachment changes.
    fn verify_attachment(&self, mount: &Path, file: &Path, _: Instant) -> io::Result<()> {
        let expected = if mount == Path::new(FIRST) && !self.wrong_attachment {
            OUTER_FIRST
        } else {
            OUTER_SECOND
        };
        if file != Path::new(expected) {
            return Err(io::Error::other("work drive attachment does not match"));
        }
        Ok(())
    }

    /// Read the Windows volume holding this VHDX.
    fn outer(&self, file: &Path) -> io::Result<DiskSpace> {
        match file.to_str().unwrap() {
            OUTER_FIRST => Ok(self.outer[0]),
            OUTER_SECOND => Ok(self.outer[1]),
            path => panic!("unexpected backing file {path}"),
        }
    }
}

/// Construct a filesystem reading using decimal GB.
fn space(free: u64, total: u64) -> DiskSpace {
    DiskSpace {
        free: free * GB,
        total: total * GB,
    }
}

/// Enter the same work selector as the native start, with an isolated policy and probe.
fn choose(
    fixture: Fixture,
    wsl: bool,
    bindings: &[(&str, &str)],
    policy: &str,
    writers: &[Unbuilt],
    end: Instant,
) -> io::Result<(PathBuf, DiskSpace)> {
    let percent = fixture.percent;
    let probe = Probe {
        volumes: fixture,
        wsl,
        files: Arc::new(
            bindings
                .iter()
                .map(|&(mount, file)| (mount.into(), file.into()))
                .collect(),
        ),
    };
    let lookup = |name: &str| match name {
        work_disks::WORKTREE_MOUNTS => Some([FIRST, SECOND].join(":").into()),
        crate::host_profile::WORKTREE_POLICY => Some(policy.into()),
        "PLANGRAPH_DISK_MIN_FREE_PERCENT" => percent.map(|value| value.to_string().into()),
        _ => None,
    };
    select_work_drive(&lookup, writers, Intent::Ask, |mount| {
        probe.sample(mount, end)
    })?
    .ok_or_else(|| io::Error::other("fixture must configure work drives"))
}

/// Select between both configured WSL drives.
fn select(fixture: Fixture, policy: &str, writers: &[Unbuilt]) -> io::Result<(PathBuf, DiskSpace)> {
    choose(
        fixture,
        true,
        &BINDINGS,
        policy,
        writers,
        Instant::now() + PASS,
    )
}

/// Ordered admission skips a full backing volume and reports the second drive's smaller space.
#[test]
fn full_backing_skips_the_first_drive() {
    let fixture = Fixture {
        outer: [space(1, 1000), space(160, 400)],
        ..Fixture::default()
    };
    let (root, disk) = select(fixture, "ordered:5:5", &[]).unwrap();
    assert_eq!(root, work_disks::worktree_root(Path::new(SECOND)));
    assert_eq!((disk.free, disk.total), (160 * GB, 1000 * GB));
}

/// Rank by the smaller free count after applying the percentage to each filesystem's own total.
#[test]
fn most_free_compares_independently_admitted_filesystems() {
    let mut fixture = Fixture {
        guest: [space(300, 1000), space(290, 1000)],
        outer: [space(100, 400), space(110, 440)],
        ..Fixture::default()
    };
    let pick = |fixture| select(fixture, "most-free:5:5", &[]);
    let (root, disk) = pick(fixture.clone()).unwrap();
    assert_eq!(root, work_disks::worktree_root(Path::new(SECOND)));
    assert_eq!(disk.free, 110 * GB);
    fixture.guest[1] = space(249, 1000);
    assert_eq!(
        pick(fixture).unwrap().0,
        work_disks::worktree_root(Path::new(FIRST))
    );
}

/// Two guests on one Windows volume both account for an unfinished writer on that volume.
#[test]
fn shared_backing_retains_writer_demand() {
    let fixture = Fixture {
        outer: [space(75, 600), space(75, 600)],
        percent: None,
        ..Fixture::default()
    };
    let writer = Unbuilt {
        cwd: Some(work_disks::worktree_root(Path::new(FIRST)).join("run")),
        build: Some(FIRST.into()),
    };
    let result = |fixture, writers: &[Unbuilt]| select(fixture, "ordered:5:5", writers);
    assert_eq!(result(fixture.clone(), &[]).unwrap().1.free, 75 * GB);
    let error = result(fixture.clone(), std::slice::from_ref(&writer)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::StorageFull);
    assert_eq!(error.to_string().matches("80 GB asked").count(), 2);
    let fixture = Fixture {
        outer: [space(80, 600); 2],
        ..fixture
    };
    assert_eq!(result(fixture, &[writer]).unwrap().1.free, 80 * GB);
}

/// A backing volume must also meet the configured byte floor for its work drive.
#[test]
fn backing_uses_the_configured_byte_floor() {
    let fixture = Fixture {
        outer: [space(41, 100), space(44, 100)],
        ..Fixture::default()
    };
    let (root, disk) = select(fixture, "ordered:40:40", &[]).unwrap();
    assert_eq!(root, work_disks::worktree_root(Path::new(SECOND)));
    assert_eq!(disk.free, 44 * GB);
}

/// A remounted guest or replaced backing file is ineligible, even with sufficient free space.
#[test]
fn identity_changes_refuse_the_affected_drive() {
    for changed in [FIRST, OUTER_FIRST] {
        let fixture = Fixture {
            changed: Some(changed),
            ..Fixture::default()
        };
        let pick = |policy| select(fixture.clone(), policy, &[]);
        assert_eq!(
            pick("ordered:5:5").unwrap().0,
            work_disks::worktree_root(Path::new(SECOND))
        );
        assert!(pick("pinned:5:5")
            .unwrap_err()
            .to_string()
            .contains("changed during measurement"));
    }
}

/// An unbound guest, a failed resolver, invalid space and an expired pass all fail closed.
#[test]
fn required_backing_must_be_current_and_available() {
    let fixture = Fixture::default();
    let mut invalid = fixture.clone();
    invalid.outer[0] = space(1, 0);
    let mut missing = fixture.clone();
    missing.unavailable = true;
    let policy = "pinned:5:5";
    let end = Instant::now() + PASS;
    let unbound = choose(fixture.clone(), true, &[], policy, &[], end);
    let expired = choose(fixture, true, &BINDINGS, policy, &[], Instant::now());
    for (result, message) in [
        (unbound, "no configured backing file"),
        (select(missing, policy, &[]), "backing file unavailable"),
        (select(invalid, policy, &[]), "invalid drive size"),
        (expired, "sampling deadline"),
    ] {
        let error = result.unwrap_err().to_string();
        assert!(error.contains(message), "{error}");
    }
}

/// Native and directly mounted Windows filesystems use their own validated guest space.
#[test]
fn native_and_direct_windows_mounts_need_only_their_own_space() {
    for wsl in [false, true] {
        let fixture = Fixture {
            direct: wsl,
            unavailable: true,
            ..Fixture::default()
        };
        let (root, disk) =
            choose(fixture, wsl, &[], "pinned:5:5", &[], Instant::now() + PASS).unwrap();
        assert_eq!(root, work_disks::worktree_root(Path::new(FIRST)));
        assert_eq!(disk.free, 400 * GB);
    }
}
