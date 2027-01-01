use super::*;
use crate::host_profile::speed::Speed;
use crate::host_profile::{DriveRole, Selection};

const HOME: &str = "/srv/fixture";

fn drive(path: &str, free_gb: u64) -> Measured {
    Measured::new(path, free_gb, Backing::Direct)
}

fn fast(mut drive: Measured, mib_s: u64) -> Measured {
    drive.speed = Some(Speed {
        write_mib_s: mib_s,
        read_mib_s: mib_s,
    });
    drive
}

fn listed(text: &str) -> Vec<(String, u32, u64)> {
    let profile = HostProfile::parse(text).unwrap();
    let mut drives: Vec<_> = profile
        .drives
        .iter()
        .map(|d| (d.path.clone(), d.order, d.min_free_gb))
        .collect();
    drives.sort_by_key(|d| d.1);
    drives
}

#[test]
fn drives_are_ordered_by_measured_speed_not_by_room() {
    let measured = [
        fast(drive("/mnt/big-slow", 900), 200),
        fast(drive("/mnt/small-fast", 100), 2000),
        drive("/mnt/unmeasured", 5000),
    ];
    let text = propose("fixture", Path::new(HOME), &measured).unwrap();
    let order: Vec<_> = listed(&text).into_iter().map(|d| d.0).collect();
    assert_eq!(
        order,
        ["/mnt/small-fast", "/mnt/big-slow", "/mnt/unmeasured"]
    );
    assert!(text.contains("Speed 2000 MiB/s write, 2000 MiB/s read"));
    assert!(text.contains("Speed not measured"));
    let profile = HostProfile::parse(&text).unwrap();
    for role in [
        DriveRole::Build,
        DriveRole::Worktree,
        DriveRole::Tmp,
        DriveRole::Cache,
    ] {
        assert_eq!(profile.rule(role), Selection::Ordered, "{role:?}");
    }
    let unmeasured_only = propose(
        "fixture",
        Path::new(HOME),
        &[drive("/mnt/a", 100), drive("/mnt/b", 400)],
    )
    .unwrap();
    let order: Vec<_> = listed(&unmeasured_only).into_iter().map(|d| d.0).collect();
    assert_eq!(order, ["/mnt/b", "/mnt/a"]);
    assert!(propose("not a host!", Path::new(HOME), &[]).is_err());
}

#[test]
fn the_system_disk_is_the_cache_folder_with_tmp_and_cache_roles_only() {
    let home = Path::new(HOME);
    let system = fast(drive("/srv/fixture/.cache", 300), 900);
    let text = propose("fixture", home, &[system, fast(drive("/mnt/w", 100), 100)]).unwrap();
    let profile = HostProfile::parse(&text).unwrap();
    assert_eq!(profile.drives[0].path, "$HOME/.cache");
    assert_eq!(profile.drives[0].roles, [DriveRole::Tmp, DriveRole::Cache]);
    assert_eq!(profile.drives_for(DriveRole::Build)[0].path, "/mnt/w");
    let only_system = propose("fixture", home, &[drive("/srv/fixture/.cache", 300)]).unwrap();
    assert!(HostProfile::parse(&only_system)
        .unwrap()
        .drives_for(DriveRole::Build)
        .is_empty());
}

#[test]
fn the_floor_keeps_forty_gib_really_free_on_the_windows_drive() {
    let on = |guest, windows| {
        Measured::new(
            "/x",
            guest,
            Backing::Windows {
                letter: 'h',
                free_gb: windows,
            },
        )
    };
    assert_eq!(on(268, 112).floor_gb(), 196);
    assert_eq!(on(202, 360).floor_gb(), DEFAULT_FLOOR_GB);
    assert_eq!(on(722, 34).floor_gb(), 728);
    assert_eq!(drive("/x", 500).floor_gb(), DEFAULT_FLOOR_GB);
    assert_eq!(
        Measured::new("/x", 500, Backing::Unknown).floor_gb(),
        DEFAULT_FLOOR_GB
    );
    let text = propose("fixture", Path::new(HOME), &[on(268, 112)]).unwrap();
    assert_eq!(listed(&text)[0].2, 196);
}

#[test]
fn the_windows_drive_comes_from_evidence_and_two_answers_are_a_contradiction() {
    let table = |letter| match letter {
        'c' => Some(78),
        'd' => Some(34),
        'e' => Some(300),
        _ => None,
    };
    assert_eq!(backing_of(false, Some('e'), None, table), Backing::Direct);
    assert_eq!(
        backing_of(true, Some('e'), None, table),
        Backing::Windows {
            letter: 'e',
            free_gb: 300
        }
    );
    assert_eq!(
        backing_of(true, None, Some('d'), table),
        Backing::Windows {
            letter: 'd',
            free_gb: 34
        }
    );
    assert_eq!(
        backing_of(true, Some('e'), Some('e'), table),
        Backing::Windows {
            letter: 'e',
            free_gb: 300
        }
    );
    assert_eq!(backing_of(true, None, None, table), Backing::Unknown);
    assert_eq!(backing_of(true, Some('z'), None, table), Backing::Unknown);
    let wrong = backing_of(true, Some('c'), Some('d'), table);
    assert_eq!(
        wrong,
        Backing::Contradiction {
            declared: 'c',
            found: 'd',
            free_gb: 34
        }
    );
    let measured = Measured::new("/mnt/wsl/pgwork", 700, wrong);
    assert_eq!(measured.real_gb(), 34);
    let text = propose("fixture", Path::new(HOME), &[measured]).unwrap();
    assert!(text.contains("says drive C: and the free space says D:"));
}

#[test]
fn a_smaller_windows_drive_caps_the_real_room_and_an_unknown_one_is_no_promise() {
    let capped = Measured::new(
        "/mnt/a",
        150,
        Backing::Windows {
            letter: 'e',
            free_gb: 300,
        },
    );
    assert_eq!(capped.real_gb(), 150);
    let tight = Measured::new(
        "/mnt/a",
        150,
        Backing::Windows {
            letter: 'c',
            free_gb: 78,
        },
    );
    assert_eq!(tight.real_gb(), 78);
    let unknown = Measured::new("/mnt/b", 746, Backing::Unknown);
    let text = propose("fixture", Path::new(HOME), &[unknown, tight]).unwrap();
    assert!(
        text.contains("78 GiB free when measured: 150 GiB in Linux, 78 GiB on Windows drive C:")
    );
    assert!(text.contains("not known, so that is not a promise"));
}

#[test]
fn a_profile_that_exists_is_never_replaced_and_differences_are_proposals() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hosts/fixture.toml");
    let home = Path::new(HOME);
    let text = propose("fixture", home, &[drive("/mnt/a", 100)]).unwrap();
    assert!(write_proposed(&path, &text).unwrap());
    let mine = "host = \"fixture\"\n# mine\n[[drives]]\npath = \"/mnt/a\"\nroles = [\"build\"]\norder = 2\n[[drives]]\npath = \"/mnt/b\"\nroles = [\"build\"]\norder = 1\n";
    std::fs::write(&path, mine).unwrap();
    assert!(!write_proposed(&path, &text).unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), mine);

    let profile = HostProfile::load(&path).unwrap();
    let measured = [
        fast(drive("/mnt/a", 100), 900),
        fast(drive("/mnt/b", 100), 100),
        fast(drive("/mnt/c", 100), 500),
    ];
    let found = differences(&profile, home, &measured);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].contains("unlisted drive /mnt/c") && found[0].contains("order = 3"));
    assert!(found[1].contains("speed order is /mnt/a, /mnt/b but the file orders /mnt/b, /mnt/a"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), mine);
    let same = [
        fast(drive("/mnt/a", 100), 100),
        fast(drive("/mnt/b", 100), 900),
    ];
    assert!(differences(&profile, home, &same).is_empty());
}

#[test]
fn an_unlisted_drive_warns_only_above_twice_the_used_one() {
    let profile = HostProfile::parse(
        "host = \"fixture\"\n[[drives]]\npath = \"/mnt/a\"\nroles = [\"build\"]\norder = 1\n",
    )
    .unwrap();
    let home = Path::new(HOME);
    let measured = [
        drive("/mnt/a", 100),
        drive("/mnt/b", 200),
        drive("/mnt/c", 201),
    ];
    assert_eq!(
        unlisted_larger(&profile, home, &measured),
        [drive("/mnt/c", 201)]
    );
    let none = HostProfile::parse("host = \"fixture\"\n").unwrap();
    assert_eq!(unlisted_larger(&none, home, &measured).len(), 3);
}

#[test]
fn an_excluded_drive_needs_a_reason_and_no_role_uses_it() {
    let text = "host = \"fixture\"\n[selection]\nbuild = \"ordered\"\n[[drives]]\npath = \"/mnt/a\"\nroles = [\"build\"]\norder = 1\nexclude = \"SMART warns\"\n[[drives]]\npath = \"/mnt/b\"\nroles = [\"build\"]\norder = 2\n";
    let profile = HostProfile::parse(text).unwrap();
    let names: Vec<_> = profile
        .drives_for(DriveRole::Build)
        .iter()
        .map(|d| d.path.clone())
        .collect();
    assert_eq!(names, ["/mnt/b"]);
    let free = |_: &crate::host_profile::Drive| Some(500);
    assert_eq!(
        profile.pick(DriveRole::Build, 0, &free).unwrap().path,
        "/mnt/b"
    );
    assert!(profile
        .drift(&|d: &crate::host_profile::Drive| (d.path == "/mnt/b").then_some(500))
        .is_empty());
    let blank = text.replace("SMART warns", "  ");
    assert!(HostProfile::parse(&blank)
        .unwrap_err()
        .contains("excluded without a reason"));
}
