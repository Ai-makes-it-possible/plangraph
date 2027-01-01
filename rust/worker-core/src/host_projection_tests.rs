use super::*;
use serde_json::json;
use std::ffi::OsStr;

/// Resolve an explicit XDG root and treat absent and empty settings alike.
#[test]
fn config_directory_uses_the_supplied_xdg_root() {
    let home = Path::new("fixture-home");
    let root = Path::new("fixture-config");
    assert_eq!(
        config_dir_with_xdg(home, Some(root.as_os_str())),
        root.join("plangraph")
    );
    for xdg in [None, Some(OsStr::new(""))] {
        assert_eq!(
            config_dir_with_xdg(home, xdg),
            home.join(".config/plangraph")
        );
    }
}

/// Keep operating-system path bytes when the XDG root is not Unicode.
#[cfg(unix)]
#[test]
fn config_directory_preserves_non_unicode_roots() {
    use std::os::unix::ffi::OsStrExt;

    let root = OsStr::from_bytes(b"fixture-\xff");
    assert_eq!(
        config_dir_with_xdg(Path::new("fixture-home"), Some(root)),
        Path::new(root).join("plangraph")
    );
}

/// Project only WSL path values the launch and listing consumers can use.
#[test]
fn round3_projection_refuses_unusable_wsl_path_segments() {
    for invalid in [
        "",
        "relative:/absolute",
        "/path with space",
        "/one::/two",
        "/one:",
    ] {
        let mut input = registry();
        input["hosts"][1]["env"]["PATH"] = json!(invalid);
        assert!(generate(&input)
            .unwrap_err()
            .to_string()
            .contains("hosts[1].env.PATH"));
    }
    let mut input = registry();
    input["hosts"][1]["env"]["PATH"] = json!("/opt/guest-bin:/usr/bin");
    assert!(generate(&input).is_ok());
}

/// Duplicate identifiers are rejected before filtering or publishing rows.
#[test]
fn round2_projection_refuses_duplicate_host_ids() {
    let mut input = registry();
    let mut duplicate = input["hosts"][1].clone();
    let hosts = input["hosts"].as_array_mut().unwrap();
    let index = hosts.len();
    hosts.push(duplicate.clone());
    for id in ["worker", "WORKER"] {
        duplicate["id"] = json!(id);
        input["hosts"][index] = duplicate.clone();
        let error = generate(&input).unwrap_err();
        assert!(
            error.to_string().contains(&format!("hosts[{index}].id")),
            "{error}"
        );
    }
}

/// Invalid projected values are refused at the host registry field that provided them.
#[test]
fn alpha_regression_projection_validates_published_fields() {
    for invalid in [
        json!(1),
        json!("/fixture; value"),
        json!("/fixture'"),
        json!("/fixture\n"),
    ] {
        let mut input = registry();
        input["hosts"][1]["env"]["PATH"] = invalid;
        assert!(generate(&input)
            .unwrap_err()
            .to_string()
            .contains("hosts[1].env.PATH"));
    }
    for invalid in [json!(null), json!(-1), json!("6144"), json!(1.2)] {
        let mut input = registry();
        input["hosts"][1]["caps"]["mem_floor_mb"] = invalid;
        assert!(generate(&input)
            .unwrap_err()
            .to_string()
            .contains("hosts[1].caps.mem_floor_mb"));
    }
    for index in [0, 1] {
        for invalid in [json!(null), json!("relative"), json!("/fixture'path")] {
            let mut input = registry();
            input["public_repos"] = json!(["other"]);
            input["hosts"][index]["repos"]["other"]["root"] = invalid;
            assert!(generate(&input)
                .unwrap_err()
                .to_string()
                .contains(&format!("hosts[{index}].repos.other.root")));
        }
    }
}

fn registry() -> Value {
    json!({
        "self": "coordinator",
        "hosts": [
            {
                "id": "local", "aliases": ["COORDINATOR"], "transport": "local",
                "repos": {"plangraph": {"root": "/srv/local"}, "other": {"root": "/srv/other"}}
            },
            {
                "id": "worker", "transport": "ssh", "os": "linux",
                "ssh_target": "remote@example.invalid", "wsl_distro": "Ubuntu",
                "env": {"PATH": "/usr/bin", "PLANGRAPH_WORK_MOUNTS": "one:two"},
                "roles": ["review"], "state_dir": "/srv/state",
                "repos": {"plangraph": {"root": "/srv/tree/"}, "other": {"root": "/srv/other"}},
                "caps": {"mem_floor_mb": 6144}
            },
            {
                "id": "windows", "transport": "ssh", "os": "windows",
                "repos": {"plangraph": {"root": "C:\\fleet\\current"}}
            }
        ]
    })
}

#[test]
fn routes_preserve_transport_fields_and_public_repositories() {
    let mut registry = registry();
    let result = generate(&registry).unwrap();
    assert_eq!(
        result[PS]["hosts"],
        json!([
            {
                "name": "worker", "target": "remote@example.invalid", "src": "/srv/tree/src",
                "wsl_distro": "Ubuntu", "env": {"PATH": "/usr/bin"}, "state_dir": "/srv/state"
            },
            {"name": "windows", "target": "windows", "win_src": "C:\\fleet\\current/src"}
        ])
    );
    let overflow = &result[OVERFLOW];
    assert_eq!(
        overflow["public_repo_ids"],
        json!({"plangraph": "/srv/local"})
    );
    assert_eq!(overflow["public_repos"], json!(["/srv/local"]));
    assert_eq!(
        overflow["hosts"]["worker"],
        json!({
            "ssh": "remote@example.invalid", "repo": "/srv/tree/", "spawner_src": "/srv/tree/src",
            "floor_mb": 6144, "wsl_distro": "Ubuntu", "env": {"PATH": "/usr/bin"},
            "roles": ["review"], "state_dir": "/srv/state", "placement_fallback": false,
            "repos": {"plangraph": "/srv/tree/"}, "session_unit": null, "registry": true,
            "remote_placement": false, "work_mounts": ["one", "two"]
        })
    );
    assert!(overflow["hosts"].get("windows").is_none());

    registry["public_repos"] = json!([]);
    assert_eq!(
        generate(&registry).unwrap()[OVERFLOW]["public_repos"],
        json!([])
    );
    registry["public_repos"] = json!(["other"]);
    registry["hosts"][1]["remote_placement"] = json!(true);
    let result = generate(&registry).unwrap();
    let overflow = &result[OVERFLOW];
    assert_eq!(overflow["public_repo_ids"], json!({"other": "/srv/other"}));
    assert_eq!(
        overflow["hosts"]["worker"]["repos"],
        json!({"other": "/srv/other"})
    );
    assert_eq!(overflow["hosts"]["worker"]["remote_placement"], json!(true));
    registry["hosts"][1]["remote_placement"] = json!("yes");
    assert_eq!(
        generate(&registry).unwrap()[OVERFLOW]["hosts"]["worker"]["remote_placement"],
        json!(false)
    );
}

#[test]
fn check_and_write_share_projection_and_refuse_invalid_fields_before_writing() {
    let directory = tempfile::tempdir().unwrap();
    let mut registry = registry();
    assert_eq!(
        sync(&registry, directory.path(), false).unwrap(),
        [PS, OVERFLOW]
    );
    assert!(!directory.path().join(PS).exists());
    assert_eq!(
        sync(&registry, directory.path(), true).unwrap(),
        [PS, OVERFLOW]
    );
    assert!(sync(&registry, directory.path(), false).unwrap().is_empty());
    let ps = directory.path().join(PS);
    let listing: Value = serde_json::from_slice(&fs::read(&ps).unwrap()).unwrap();
    let overflow: Value =
        serde_json::from_slice(&fs::read(directory.path().join(OVERFLOW)).unwrap()).unwrap();
    assert_eq!(listing["hosts"][0]["state_dir"], "/srv/state");
    assert_eq!(overflow["hosts"]["worker"]["state_dir"], "/srv/state");
    fs::write(
        &ps,
        r#"{"hosts":[{"name":"worker","win_src":"C:/old/src"}]}"#,
    )
    .unwrap();
    assert_eq!(sync(&registry, directory.path(), true).unwrap(), [PS]);
    let original = fs::read(&ps).unwrap();

    registry["hosts"][1]["id"] = json!("a.b");
    let error = sync(&registry, directory.path(), true)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("hosts[1].id") && error.contains("a.b"),
        "{error}"
    );
    assert_eq!(fs::read(&ps).unwrap(), original);
    registry["hosts"][1]["id"] = json!("worker");
    registry["hosts"][1]["repos"]["plangraph"]["root"] = json!("bad\npath");
    let error = sync(&registry, directory.path(), true)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("hosts[1].repos.plangraph.root") && error.contains(r"bad\npath"),
        "{error}"
    );
    assert_eq!(error.lines().count(), 1);
    assert_eq!(fs::read(&ps).unwrap(), original);
}
