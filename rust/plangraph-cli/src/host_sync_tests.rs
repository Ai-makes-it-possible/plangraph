//! Unit tests of the PATH synchronization.
use super::data_dir::data_dir_from_hosts_json;
use super::*;

fn make_exec(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[cfg(unix)]
    pg_worker_core::executable_test_support::write_executable(path, "#!/bin/sh\nexit 0\n");
    #[cfg(not(unix))]
    fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
}

#[test]
fn parse_args_validates_flags() {
    let args: Vec<OsString> = ["--data-dir", "/a", "--bin-dir", "/b"]
        .into_iter()
        .map(OsString::from)
        .collect();
    assert_eq!(
        parse_args(&args).unwrap(),
        Options {
            data_dir: Some(PathBuf::from("/a")),
            bin_dir: Some(PathBuf::from("/b")),
        }
    );
    assert!(parse_args(&[OsString::from("--data-dir")]).is_err());
    assert!(parse_args(&[OsString::from("--bogus"), OsString::from("x")]).is_err());
    let unknown = parse_args(&[OsString::from("--bogus")]).unwrap_err();
    assert!(unknown.contains("unknown argument --bogus"), "{unknown}");
}

#[test]
fn trailing_slash_and_missing_dir_on_path_match() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join(".local/bin");
    let with_slash = OsString::from(format!("{}/", target.display()));
    assert!(dir_on_path(&target, Some(&with_slash)));
    assert!(!dir_on_path(&target, Some(OsStr::new("/usr/bin"))));
    #[cfg(unix)]
    {
        let real_home = root.path().join("real-home");
        let link_home = root.path().join("link-home");
        fs::create_dir_all(&real_home).unwrap();
        std::os::unix::fs::symlink(&real_home, &link_home).unwrap();
        assert!(dir_on_path(
            &link_home.join(".local/bin"),
            Some(real_home.join(".local/bin").as_os_str()),
        ));
    }
}

/// An unhealthy WSL handler adds one warning without changing tool reconciliation.
#[test]
fn host_registry_resolves_data_checkout_root_case_insensitively() {
    let root = tempfile::tempdir().unwrap();
    let config_dir = root.path().join("xdg/plangraph");
    fs::create_dir_all(&config_dir).unwrap();
    let data = root.path().join("custom-data");
    make_exec(&data.join("router/bin/handoff-check"));
    make_exec(&data.join("router/bin/resume-digest"));
    make_exec(&data.join("router/bin/fleet-name"));
    let code_root = root.path().join("code-repo");
    let decisions_root = root.path().join("decisions-repo");
    fs::create_dir_all(&code_root).unwrap();
    fs::create_dir_all(&decisions_root).unwrap();
    fs::write(
        config_dir.join("hosts.json"),
        serde_json::json!({
            "version": 1,
            "self": "workstation",
            "hosts": [{
                "id": "workstation",
                "aliases": ["workst"],
                "repos": {
                    "decisions": {"root": decisions_root},
                    "plangraph": {"root": code_root},
                    "private-data": {"root": data}
                }
            }]
        })
        .to_string(),
    )
    .unwrap();
    let bin = root.path().join(".local/bin");
    let env = Env {
        path: Some(OsString::from(bin.as_os_str())),
        home: Some(root.path().to_path_buf()),
        xdg_config_home: Some(root.path().join("xdg")),
        pg_data_dir: None,
        host_name: Some("WORKST".into()),
    };
    assert_eq!(
        data_dir_from_hosts_json(Some(root.path()), Some(&root.path().join("xdg")), None),
        Some(("private-data".to_string(), data.clone()))
    );
    let (code, lines) = sync_with_interop(&Options::default(), &env, Status::Missing);
    assert_eq!(code, 0, "{lines:?}");
    let (warning, lines) = lines.split_first().expect("WSL interop warning");
    assert_eq!(
        warning,
        r#"WARN host-sync WORKST WSLInterop missing. Run sudo "$(command -v plangraph)" setup apply --component wsl-interop"#
    );
    let (muse, links) = lines.split_first().expect("Muse availability line");
    assert_eq!(
        muse,
        "WARN muse: missing from PATH and the user installation directory"
    );
    assert_eq!(links.len(), FLEET_TOOLS.len(), "{lines:?}");
    assert!(links.iter().all(|l| l.starts_with("LINKED ")), "{lines:?}");
}
