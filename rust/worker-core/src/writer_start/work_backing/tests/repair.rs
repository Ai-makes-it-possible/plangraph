use super::*;
use crate::{
    cargo_build_target::BUILD_MOUNTS,
    host_profile::HostProfile,
    writer_start::{next_start, next_start_with_work},
};

/// An exhausted probe budget does not expire a healthy independent observation.
#[test]
fn slow_candidate_leaves_a_healthy_observation_eligible() {
    let probe = Probe::from_drives(Fixture::default(), false, "", Vec::new()).unwrap();
    let cutoff = Instant::now() + PASS - USE_MARGIN;
    let early = probe.sample(Path::new(FIRST), cutoff).unwrap();
    assert!(early.expires.unwrap() > cutoff);
    let lookup = |key: &str| (key == work_disks::WORKTREE_MOUNTS).then(|| "/first:/second".into());
    let (root, _) = select_work_drive(&lookup, &[], Intent::Ask, |mount| {
        if mount == Path::new(FIRST) {
            Ok(early)
        } else {
            probe.sample(mount, Instant::now())
        }
    })
    .unwrap()
    .unwrap();
    assert_eq!(root, work_disks::worktree_root(Path::new(FIRST)));
}

/// A configured file with room cannot authorize a guest attached to another virtual disk.
#[test]
fn mismatched_attachment_skips_the_first_drive() {
    let fixture = Fixture {
        wrong_attachment: true,
        ..Fixture::default()
    };
    let error = select(fixture.clone(), "pinned:5:5", &[]).unwrap_err();
    assert!(error.to_string().starts_with("disk_low:"));
    assert!(error.to_string().contains("attachment does not match"));
    let (root, _) = select(fixture, "ordered:5:5", &[]).unwrap();
    assert_eq!(root, work_disks::worktree_root(Path::new(SECOND)));
}

/// A Windows mount shares writer demand with other paths on the same backing volume.
#[test]
fn direct_windows_volume_includes_shared_writer_demand() {
    let fixture = Fixture {
        guest: [space(75, 600); 2],
        direct: true,
        percent: None,
        ..Fixture::default()
    };
    let writer = Unbuilt {
        cwd: Some(work_disks::worktree_root(Path::new(SECOND)).join("run")),
        build: Some(SECOND.into()),
    };
    let pick = |writers: &[Unbuilt]| {
        choose(
            fixture.clone(),
            true,
            &[],
            "pinned:5:5",
            writers,
            Instant::now() + PASS,
        )
    };
    assert_eq!(pick(&[]).unwrap().1.free, 75 * GB);
    assert!(pick(&[writer])
        .unwrap_err()
        .to_string()
        .contains("80 GB asked"));
}

/// Require DrvFS evidence for the exact containing row of direct mounts and backing paths.
#[test]
fn windows_volume_requires_drvfs_evidence_on_9p() {
    let table = b"1 0 0:20 / /drv rw - drvfs Q: rw\n\
                  2 0 0:21 / /win rw - 9p Q: rw,aname=drvfs;path=Q:\n\
                  3 2 0:22 / /win/share rw - 9p share rw,aname=drvfs-other\n";
    for (path, volume) in [
        ("/drv/disk.vhdx", Some("/drv")),
        ("/win", Some("/win")),
        ("/win/disk.vhdx", Some("/win")),
        ("/win/share/disk.vhdx", None),
    ] {
        assert_eq!(
            windows_volume_at(table, Path::new(path)).unwrap(),
            volume.map(PathBuf::from)
        );
    }
}

/// Parse the profile used by a staged receiver and exercise the take path with synthetic mounts.
#[test]
fn profile_backing_changes_the_staged_receiver_take() {
    struct Build(PathBuf);
    impl MountProbe for Build {
        fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
            Ok(vec![self.0.clone()])
        }
        /// Model the build mount and its contents on a separate device from its parent.
        fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
            let device = if path.starts_with(&self.0) { 17 } else { 18 };
            Ok((device, 1))
        }
        fn writable(&self, _: &Path, _: bool) -> bool {
            true
        }
        fn sample(&self, _: &Path) -> io::Result<DiskSpace> {
            Ok(space(500, 1000))
        }
    }
    let state = tempfile::tempdir().unwrap();
    let profile_path = state.path().join("profile.toml");
    fs::write(
        &profile_path,
        r#"
host = "fixture"
[[drives]]
path = "/first"
roles = ["worktree"]
order = 1
[drives.wsl]
vhdx = 'Q:\first.vhdx'
task = "fixture-first"
[[drives]]
path = "/second"
roles = ["worktree"]
order = 2
[drives.wsl]
vhdx = 'Q:\second.vhdx'
task = "fixture-second"
"#,
    )
    .unwrap();
    let profile = HostProfile::load(&profile_path).unwrap();
    let fixture = Fixture {
        outer: [space(1, 1000), space(160, 400)],
        ..Fixture::default()
    };
    let build = Build(state.path().canonicalize().unwrap());
    let lookup = |key: &str| match key {
        work_disks::WORKTREE_MOUNTS => Some("/first:/second".into()),
        crate::host_profile::WORKTREE_POLICY => Some("ordered:5:5".into()),
        BUILD_MOUNTS => Some(build.0.clone().into_os_string()),
        _ => None,
    };
    let baseline = next_start(
        &lookup,
        &[],
        None,
        "fixture",
        Intent::Take,
        |mount| fixture.guest(mount, Instant::now()),
        &build,
    )
    .unwrap();
    assert_eq!(
        baseline.work.unwrap().0,
        work_disks::worktree_root(Path::new(FIRST))
    );
    let probe = Probe::from_drives(fixture, true, "", profile.drives).unwrap();
    let end = Instant::now() + PASS;
    let guarded = next_start_with_work(
        &lookup,
        &[],
        None,
        "fixture",
        Intent::Take,
        |mount| probe.sample(mount, end),
        &build,
    )
    .unwrap();
    assert_eq!(
        guarded.work.unwrap().0,
        work_disks::worktree_root(Path::new(SECOND))
    );
}
