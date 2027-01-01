use super::*;

fn profile(selection: &str) -> HostProfile {
    HostProfile::parse(&format!(
        r#"
host = "build-1"
python_env = "$HOME/code/plangraph/.venv"
max_writers = 6
pool_slots = 4
[traits]
arch = "x86_64"
cpus = 32
gpu = true
net = "fast"
[selection]
build = "{selection}"
[[drives]]
path = "/mnt/a"
roles = ["build", "worktree"]
order = 1
min_free_gb = 50
[[drives]]
path = "/mnt/b/"
roles = ["build", "tmp"]
order = 2
min_free_gb = 50
[[drives]]
path = "/mnt/c"
roles = ["cache"]
order = 3
min_free_gb = 0
"#
    ))
    .unwrap()
}

fn free<'a>(table: &'a [(&'a str, u64)]) -> impl Fn(&Drive) -> Option<u64> + 'a {
    move |d| table.iter().find(|(p, _)| *p == d.path).map(|(_, f)| *f)
}

fn names(picks: &[Option<&Drive>]) -> Vec<String> {
    picks
        .iter()
        .map(|d| d.map_or("none".into(), |d| d.path.clone()))
        .collect()
}

#[test]
fn zero_writer_places_preserves_the_cargo_pool_minimum() {
    let profile =
        HostProfile::parse("host = \"fixture\"\nwriter_places = 0\npool_slots = 1\n").unwrap();
    assert_eq!(profile.writer_limit(), Some(0));
    assert_eq!(profile.pool_slots, Some(1));
    assert!(HostProfile::parse("host = \"fixture\"\nwriter_places = 0\npool_slots = 0\n").is_err());
}

#[test]
fn explicit_writer_places_wins_and_projects_have_separate_limits() {
    let profile = HostProfile::parse(
        "host = \"fixture\"\nmax_writers = 8\nwriter_places = 2\n[project_writer_places]\nstandalone = 10\n",
    )
    .unwrap();
    assert_eq!(profile.writer_limit(), Some(2));
    assert_eq!(profile.project_writer_places["standalone"], 10);
    assert!(
        HostProfile::parse("host = \"fixture\"\n[project_writer_places]\nstandalone = 1025\n")
            .is_err()
    );
}

#[test]
fn round_robin_selects_two_build_drives_alternately() {
    let p = profile("round-robin");
    let table = [("/mnt/a", 500), ("/mnt/b/", 500)];
    let picks: Vec<_> = (0..4)
        .map(|n| p.pick(DriveRole::Build, n, &free(&table)))
        .collect();
    assert_eq!(names(&picks), ["/mnt/a", "/mnt/b/", "/mnt/a", "/mnt/b/"]);
}

#[test]
fn round_robin_skips_a_drive_without_room() {
    let p = profile("round-robin");
    let table = [("/mnt/a", 10), ("/mnt/b/", 500)];
    let picks: Vec<_> = (0..3)
        .map(|n| p.pick(DriveRole::Build, n, &free(&table)))
        .collect();
    assert_eq!(names(&picks), ["/mnt/b/", "/mnt/b/", "/mnt/b/"]);
}

#[test]
fn ordered_selects_the_first_drive_with_room() {
    let p = profile("ordered");
    let roomy = [("/mnt/a", 500), ("/mnt/b/", 900)];
    assert_eq!(
        p.pick(DriveRole::Build, 7, &free(&roomy)).unwrap().path,
        "/mnt/a"
    );
    let full = [("/mnt/a", 49), ("/mnt/b/", 900)];
    assert_eq!(
        p.pick(DriveRole::Build, 7, &free(&full)).unwrap().path,
        "/mnt/b/"
    );
}

#[test]
fn most_free_selects_the_roomiest_and_breaks_ties_by_order() {
    let p = profile("most-free");
    let table = [("/mnt/a", 100), ("/mnt/b/", 300)];
    assert_eq!(
        p.pick(DriveRole::Build, 0, &free(&table)).unwrap().path,
        "/mnt/b/"
    );
    let tie = [("/mnt/a", 300), ("/mnt/b/", 300)];
    assert_eq!(
        p.pick(DriveRole::Build, 0, &free(&tie)).unwrap().path,
        "/mnt/a"
    );
}

#[test]
fn pinned_never_falls_back_to_another_drive() {
    let p = profile("pinned");
    let ok = [("/mnt/a", 500), ("/mnt/b/", 900)];
    assert_eq!(
        p.pick(DriveRole::Build, 3, &free(&ok)).unwrap().path,
        "/mnt/a"
    );
    let full = [("/mnt/a", 1), ("/mnt/b/", 900)];
    assert!(p.pick(DriveRole::Build, 3, &free(&full)).is_none());
}

#[test]
fn a_missing_or_full_drive_is_drift() {
    let p = profile("ordered");
    let table = [("/mnt/a", 20)];
    let found = p.drift(&free(&table));
    assert_eq!(
        found.iter().map(ToString::to_string).collect::<Vec<_>>(),
        [
            "drive below min_free_gb: /mnt/a: free 20 GB, need 50 GB",
            "drive missing: /mnt/b/",
            "drive missing: /mnt/c",
        ]
    );
    let healthy = [("/mnt/a", 60), ("/mnt/b/", 60), ("/mnt/c", 0)];
    assert!(p.drift(&free(&healthy)).is_empty());
}

#[test]
fn the_generated_env_carries_the_profile_paths() {
    let p = profile("ordered");
    let table = [("/mnt/a", 500), ("/mnt/b/", 500), ("/mnt/c", 5)];
    let env = p.env("/srv/h", 0, &free(&table));
    let get = |key: &str| env.get(key).map(String::as_str);
    assert_eq!(get("PLANGRAPH_BUILD_MOUNTS"), Some("/mnt/a:/mnt/b"));
    assert_eq!(get("PLANGRAPH_WORKTREE_MOUNTS"), Some("/mnt/a"));
    assert_eq!(
        get("PLANGRAPH_CARGO_TARGET_DIR"),
        Some("/mnt/a/plangraph/cargo-target")
    );
    assert_eq!(get("TMPDIR"), Some("/mnt/b/plangraph/tmp"));
    assert_eq!(get("XDG_CACHE_HOME"), Some("/mnt/c/plangraph/cache"));
    assert_eq!(get("PLANGRAPH_POOL_SLOTS"), Some("4"));
    assert_eq!(
        get("PREFLIGHT_PYTHON"),
        Some("/srv/h/code/plangraph/.venv/bin/python")
    );
    let file = p.env_file("/srv/h", 0, &free(&table));
    assert!(file.contains("TMPDIR=\"/mnt/b/plangraph/tmp\"\n"), "{file}");
    assert_eq!(
        p.python_bin().as_deref(),
        Some("$HOME/code/plangraph/.venv/bin")
    );
}

#[test]
fn the_schema_refuses_what_placement_cannot_read() {
    let bad = |extra: &str| HostProfile::parse(&format!("host = \"h\"\n{extra}")).unwrap_err();
    assert!(bad("surprise = 1").contains("invalid"));
    assert!(bad("[[drives]]\npath = \"mnt\"\nroles = [\"build\"]\norder = 1").contains("absolute"));
    assert!(bad("[[drives]]\npath = \"/m\"\nroles = []\norder = 1").contains("no role"));
    let two = "[[drives]]\npath = \"/m\"\nroles = [\"build\"]\norder = 1\n[[drives]]\npath = \"/n\"\nroles = [\"tmp\"]\norder = 1";
    assert!(bad(two).contains("order 1 is used twice"));
    assert!(bad("[selection]\nbuild = \"ordered\"").contains("no drive with that role"));
    assert!(bad("[selection]\nbuild = \"fastest\"").contains("invalid"));
    assert!(bad("pool_slots = 0").contains("1 to 1024"));
    assert!(HostProfile::parse("host = \"Bad Host\"")
        .unwrap_err()
        .contains("registry id"));
}

#[test]
fn a_checkout_is_picked_by_the_origin_of_the_local_checkout() {
    let p = HostProfile::parse(
        "host = \"h\"\n[checkouts]\nplangraph = \"$HOME/code/plangraph\"\nsite-data = \"/srv/data\"",
    )
    .unwrap();
    for (origin, want) in [
        ("https://example.invalid/org/site-data.git", "/srv/data"),
        ("git@example.invalid:org/site-data", "/srv/data"),
        (
            "https://example.invalid/org/plangraph/",
            "$HOME/code/plangraph",
        ),
    ] {
        assert_eq!(
            p.checkout_for_origin(origin).map(|(_, path)| path),
            Some(want),
            "{origin}"
        );
    }
    assert!(p
        .checkout_for_origin("https://example.invalid/org/other.git")
        .is_none());
    assert!(HostProfile::parse("host = \"h\"\n[checkouts]\nx = \"rel\"").is_err());
}

#[test]
fn every_checked_in_profile_passes_the_schema() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configuration/hosts");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "toml") {
            let loaded =
                HostProfile::load(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(
                path.file_stem().unwrap().to_str(),
                Some(loaded.host.as_str())
            );
            seen += 1;
        }
    }
    assert!(
        seen > 0,
        "configuration/hosts holds at least the example profile"
    );
}

#[test]
fn generated_environment_carries_drive_policy_for_runtime_placement() {
    let p = profile("ordered");
    let table = [];
    let env = p.env("/fixture/home", 0, &free(&table));
    assert_eq!(
        env.get("PLANGRAPH_BUILD_DRIVE_POLICY").map(String::as_str),
        Some("ordered:50:50")
    );
    assert_eq!(
        env.get(crate::cargo_build_target::BUILD_SELECTION)
            .map(String::as_str),
        Some("ordered")
    );
}

/// Runtime admission reads the mount list and floors emitted for its platform.
#[test]
fn persisted_mount_order_and_floors_apply_to_runtime_disk_selection() {
    use crate::{disk_runtime::DiskSpace, work_disks};
    use std::{ffi::OsStr, path::Path};

    let [preferred, fallback] = if cfg!(windows) {
        ["D:/", "G:/"]
    } else {
        ["/mnt/a", "/mnt/b"]
    };
    let mut p = profile("ordered");
    p.selection.insert(DriveRole::Worktree, Selection::Ordered);
    p.drives[0].path = preferred.into();
    p.drives[1].path = fallback.into();
    p.drives[1].roles.push(DriveRole::Worktree);
    let env = p.env("/fixture/home", 0, &free(&[]));
    let probe = |free_a| {
        move |path: &Path| {
            let free = if path == Path::new(preferred) {
                free_a
            } else {
                90
            };
            Ok(DiskSpace {
                total: 100 << 30,
                free: free << 30,
            })
        }
    };
    let selected = |free_a| {
        work_disks::worktree_disk_with_policy(
            env.get(work_disks::WORKTREE_MOUNTS).map(OsStr::new),
            None,
            env.get(WORKTREE_POLICY).map(OsStr::new),
            probe(free_a),
        )
        .unwrap()
        .unwrap()
        .0
    };
    assert_eq!(
        selected(50),
        Path::new(preferred).join("plangraph/worktrees")
    );
    assert_eq!(
        selected(49),
        Path::new(fallback).join("plangraph/worktrees")
    );
}

#[test]
fn explicit_drive_floors_do_not_inherit_the_legacy_percentage_default() {
    use crate::{disk_runtime::DiskSpace, work_disks};
    use std::ffi::OsStr;
    let mounts = std::env::join_paths(["/preferred", "/fallback"]).unwrap();
    let probe = |path: &Path| {
        Ok(DiskSpace {
            free: if path.ends_with("preferred") {
                8 << 30
            } else {
                50 << 30
            },
            total: 100 << 30,
        })
    };
    let selected = |percent| {
        work_disks::worktree_disk_with_policy(
            Some(&mounts),
            percent,
            Some(OsStr::new("ordered:8:8")),
            probe,
        )
        .unwrap()
        .unwrap()
        .0
    };
    assert!(selected(None).starts_with("/preferred"));
    assert!(selected(Some(OsStr::new("10"))).starts_with("/fallback"));
}

#[cfg(target_os = "linux")]
#[test]
fn an_unmounted_build_drive_is_not_sampled_as_the_parent_filesystem() {
    let fixture = tempfile::tempdir().unwrap();
    let mount = fixture.path().join("mount-stub");
    std::fs::create_dir(&mount).unwrap();
    let p = HostProfile::parse(&format!(
        "host = \"fixture-worker\"\n[[drives]]\npath = {:?}\nroles = [\"build\"]\norder = 1\n",
        mount.to_str().unwrap(),
    ))
    .unwrap();
    let drives = p.drift(&|drive| drive.local_free_gb(fixture.path()));
    assert_eq!(drives.len(), 1);
    assert!(matches!(&drives[0], Drift::Missing(path) if Path::new(path) == mount));
}

#[test]
fn native_drive_profiles_keep_the_drive_letter_and_order_in_generated_paths() {
    let profile = HostProfile::parse(
        r#"
host = "fixture-worker"
[selection]
worktree = "ordered"
build = "ordered"
tmp = "ordered"
[[drives]]
path = 'd:\'
roles = ["worktree", "build", "tmp"]
order = 1
min_free_gb = 10
ssd = true
[[drives]]
path = "G:/"
roles = ["worktree", "build"]
order = 2
min_free_gb = 50
"#,
    )
    .unwrap();
    let generated = profile.env("C:/fixture/state", 0, &|drive| {
        Some(if drive.order == 1 { 20 } else { 60 })
    });
    assert_eq!(generated[crate::work_disks::WORKTREE_MOUNTS], "D:/;G:/");
    assert_eq!(generated[WORKTREE_POLICY], "ordered:10:50");
    assert_eq!(
        generated["PLANGRAPH_CARGO_TARGET_DIR"],
        "D:/plangraph/cargo-target"
    );
    assert!(!generated.contains_key(crate::cargo_build_target::BUILD_MOUNTS));
    assert_eq!(generated["TEMP"], "D:/plangraph/tmp");
    assert_eq!(generated["TMP"], "D:/plangraph/tmp");
    assert_eq!(
        HostProfile::repo_of_origin(r"D:\repos\Example.Project.git"),
        Some("Example.Project")
    );
}

#[test]
fn round_two_omitted_drive_floor_is_distinct_from_zero() {
    let profile = HostProfile::parse(
        "host='fixture'\n[[drives]]\npath='/fixture/a'\norder=1\nroles=['build']\n[[drives]]\npath='/fixture/b'\norder=2\nroles=['build']\nmin_free_gb=0",
    ).unwrap();
    assert!(profile.drives[0].min_free_gb > 0);
    assert_eq!(profile.drives[1].min_free_gb, 0);
}

#[test]
fn round_two_environment_file_preserves_backslashes_and_quotes() {
    let profile = profile("pinned");
    let home = "/fixture/trailing\\backslash\"name";
    assert!(profile.env_file(home, 0, &|_| None).contains(
        r#"PREFLIGHT_PYTHON="/fixture/trailing\\backslash\"name/code/plangraph/.venv/bin/python""#
    ));
}

/// A WSL disk's backing file and logon task are profile data, included in missing-mount findings.
#[test]
fn wsl_drive_reports_the_logon_task_when_the_mount_is_missing() {
    let profile = HostProfile::parse(
        r#"
host = "example-host"
[[drives]]
path = "/mnt/wsl/work-a"
roles = ["build", "worktree"]
order = 1
[drives.wsl]
vhdx = 'Q:\wsl\work-a.vhdx'
task = "example-work-disk"
"#,
    )
    .unwrap();
    let findings = profile.drift(&|_| None);
    assert_eq!(findings.len(), 1);
    let finding = findings[0].to_string();
    assert!(finding.contains("/mnt/wsl/work-a"), "{finding}");
    assert!(finding.contains("example-work-disk"), "{finding}");
}

/// An invalid cutoff falls back to the legacy value, while a valid profile wins.
#[test]
fn placement_cpu_threshold_tries_each_source_for_a_valid_cutoff() {
    let checkout = tempfile::tempdir().unwrap();
    let path = HostProfile::path_in(checkout.path(), "fixture");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let cutoff = |legacy| HostProfile::placement_cpu_threshold(checkout.path(), "fixture", legacy);
    for invalid in ["0.0", "-0.5", "nan", "inf"] {
        std::fs::write(
            &path,
            format!("host = \"fixture\"\ncpu_load_threshold = {invalid}\n"),
        )
        .unwrap();
        assert_eq!(cutoff(Some(0.6)), 0.6, "{invalid}");
    }
    std::fs::write(path, "host = \"fixture\"\ncpu_load_threshold = 0.7\n").unwrap();
    assert_eq!(cutoff(Some(0.6)), 0.7);
}

/// Hygiene drive limits are optional and must be ordered when both are set.
#[test]
fn hygiene_drive_limits_validate_before_use() {
    let parse = |limits| {
        HostProfile::parse(&format!(
            "host = 'fixture'\n[[drives]]\npath = '/mnt/example'\nroles = ['build']\norder = 1\n{limits}"
        ))
    };
    for limits in [
        "",
        "alarm_free_gb = 17",
        "cleanup_free_gb = 23",
        "alarm_free_gb = 17\ncleanup_free_gb = 23",
    ] {
        assert!(parse(limits).is_ok(), "{limits}");
    }
    for limits in [
        "alarm_free_gb = 23\ncleanup_free_gb = 23",
        "alarm_free_gb = 24\ncleanup_free_gb = 23",
    ] {
        assert!(
            parse(limits).unwrap_err().contains("must exceed"),
            "{limits}"
        );
    }
}
