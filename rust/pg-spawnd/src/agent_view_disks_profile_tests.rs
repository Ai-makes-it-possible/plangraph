use super::{size, FIVE};
use crate::agent_view_disks::section_from_mounts;
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

/// The measuring section reads the trusted profile and keeps a masked row for an unmounted drive.
#[test]
fn section_reads_the_trusted_host_profile() {
    use crate::agent_view_resources::{Configured, Sources};
    use pg_worker_core::host_profile::HostProfile;
    use std::fs;

    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("fixture-account");
    fs::create_dir(&home).unwrap();
    fs::create_dir(home.join(".cache")).unwrap();
    fs::create_dir(home.join("x")).unwrap();
    let profile = HostProfile::path_in(&home.join("checkout"), "tower-1");
    let registry = json!({"self":"tower-1","hosts":[{"id":"tower-1",
        "repos":{"plangraph":{"root":"~/checkout"}}}]});
    fs::write(home.join("hosts.json"), registry.to_string()).unwrap();
    let table =
        format!("{FIVE}/dev/sdf /mnt/pgwork-c ext4 rw 0 0\n/dev/sdd /mnt/fixture-root ext4 rw 0 0");
    let measure = || {
        let from = Sources {
            host: Configured::read_from(&home, &home, None, false),
            probe: None,
            home: home.clone(),
            state: home.join("state"),
            until: Instant::now() + Duration::from_secs(2),
        };
        let sizes = Arc::new(|_: &Path| Ok(size(100, 10, 90)));
        section_from_mounts(&from, &|_| {}, &table, true, sizes, Vec::new, &|| Some('H'))
    };
    let unconfigured = measure();
    assert_eq!(unconfigured["used"], 6);
    for disk in unconfigured["rows"].as_array().unwrap() {
        assert_eq!(disk.get("limit_gb"), Some(&Value::Null));
    }
    assert_eq!(unconfigured["rows"][5]["backing_drive"], "C:");

    fs::create_dir_all(profile.parent().unwrap()).unwrap();
    fs::write(
        &profile,
        r#"host = "tower-1"
[[drives]]
path = "/mnt/pgwork-c"
roles = ["worktree"]
order = 1
min_free_gb = 18
wsl = { vhdx = 'D:\fixture.vhdx', task = "fixture" }
[[drives]]
path = "/media/fixture-account"
roles = ["worktree"]
order = 2
min_free_gb = 24
[[drives]]
path = "$HOME/.cache"
roles = ["cache"]
order = 3
min_free_gb = 30
[[drives]]
path = "~/x"
roles = ["tmp"]
order = 4
min_free_gb = 42
"#,
    )
    .unwrap();
    let configured = measure();
    assert_eq!(configured["rows"][0]["name"], "/");
    assert_eq!(configured["rows"][0]["limit_gb"], 42);
    assert_eq!(configured["rows"][0]["backing_drive"], "H:");
    assert_eq!(configured["rows"][5]["limit_gb"], 18);
    assert_eq!(configured["rows"][5]["backing_drive"], "D:");
    assert_eq!(configured["used"], 7);
    let missing = &configured["rows"][6];
    assert_eq!(missing["profiled"], true);
    assert_eq!(missing["name"], "media");
    assert_eq!(missing["reason"], "missing");
    for field in [
        "used_gb",
        "free_gb",
        "total_gb",
        "limit_gb",
        "usable_free_gb",
    ] {
        assert_eq!(missing.get(field), Some(&Value::Null), "{field}");
    }
    let mut root_override = fs::read_to_string(&profile).unwrap();
    root_override.push_str(
        r#"
[[drives]]
path = "/mnt/fixture-root"
roles = ["worktree"]
order = 5
min_free_gb = 15
wsl = { vhdx = 'F:\fixture.vhdx', task = "fixture" }
"#,
    );
    fs::write(profile, root_override).unwrap();
    let overridden = measure();
    assert_eq!(overridden["rows"][0]["backing_drive"], "F:");
    assert_eq!(overridden["rows"][0]["limit_gb"], 42);
}

#[test]
fn section_caps_root_after_handing_over_measured_rows() {
    use crate::agent_view_resources::{Configured, Sources};
    use std::cell::Cell;

    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().to_owned();
    let from = Sources {
        host: Configured::read_from(&home, &home, None, false),
        probe: None,
        state: home.join("state"),
        home,
        until: Instant::now() + Duration::from_secs(2),
    };
    let sizes = Arc::new(|path: &Path| {
        Ok(if path == Path::new("/") {
            size(1000, 250, 750)
        } else {
            size(100, 44, 56)
        })
    });
    let sent = Cell::new(false);
    let measured = section_from_mounts(
        &from,
        &|early| {
            assert_eq!(early["rows"][0]["free_gb"], 750.0);
            assert_eq!(early["rows"][0]["backing_unknown"], true);
            sent.set(true);
        },
        "/dev/sda / ext4 rw 0 0\nD:\\ /mnt/d drvfs rw 0 0",
        true,
        sizes,
        Vec::new,
        &|| {
            assert!(sent.get());
            Some('D')
        },
    );
    let root = &measured["rows"][0];
    assert_eq!(root["name"], "/");
    assert_eq!(root["backing_drive"], "D:");
    assert_eq!(root["backing_unknown"], false);
    assert_eq!(root["free_gb"], 750.0);
    assert_eq!(root["usable_free_gb"], 56.0);
}
