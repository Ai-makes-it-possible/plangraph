use pg_worker_core::{host_profile::HostProfile, work_disks::WORKTREE_MOUNTS};
use plangraph_cli::site::config::SiteConfig;
use plangraph_cli::site::host_profile::run;
use std::fs;
use std::path::Path;

fn setup(drive: &Path) -> (tempfile::TempDir, SiteConfig, String) {
    let home = tempfile::tempdir().unwrap();
    let product = home.path().join("product");
    fs::create_dir_all(product.join("configuration/hosts")).unwrap();
    fs::write(
        product.join("configuration/hosts/box.toml"),
        format!(
            "host = \"box\"\npool_slots = 2\n[[drives]]\npath = \"{}\"\nroles = [\"build\"]\norder = 1\nmin_free_gb = 1\n[[drives]]\npath = \"{}\"\nroles = [\"tmp\"]\norder = 2\n",
            drive.display(),
            home.path().join("absent").display()
        ),
    )
    .unwrap();
    let cfg =
        SiteConfig::parse(&format!("[paths]\ncheckout = \"{}\"\n", product.display())).unwrap();
    (home, cfg, "box".into())
}

#[test]
fn a_missing_drive_is_a_drift_finding_and_a_present_one_is_not() {
    let drive = tempfile::tempdir().unwrap();
    let (home, cfg, host) = setup(drive.path());
    let drift = run(home.path(), &cfg, &["drift".into(), host.clone()]).unwrap();
    assert_eq!(drift, 1, "the absent tmp drive is drift");
    assert_eq!(
        run(home.path(), &cfg, &["check".into(), host.clone()]).unwrap(),
        0
    );
    assert_eq!(run(home.path(), &cfg, &["env".into(), host]).unwrap(), 0);
    assert!(run(home.path(), &cfg, &["env".into(), "nobody".into()]).is_err());
}

#[test]
fn home_prefixes_expand_for_the_local_host() {
    for (drive, expected) in [
        ("$HOME/a", "/srv/synthetic/a"),
        ("~/a", "/srv/synthetic/a"),
        ("/mnt/a", "/mnt/a"),
    ] {
        let profile = HostProfile::parse(&format!(
            "host = \"box\"\n[[drives]]\npath = \"{drive}\"\nroles = [\"worktree\"]\norder = 1\n"
        ))
        .unwrap();
        assert_eq!(
            profile.env("/srv/synthetic", 0, &|_| None)[WORKTREE_MOUNTS],
            expected
        );
    }
}

#[test]
fn propose_writes_a_missing_profile_and_never_replaces_one() {
    let drive = tempfile::tempdir().unwrap();
    let (home, cfg, host) = setup(drive.path());
    let existing = home.path().join("product/configuration/hosts/box.toml");
    let before = fs::read_to_string(&existing).unwrap();
    let write = [
        "propose".into(),
        host,
        "--write".into(),
        "--no-speed".into(),
    ];
    assert_eq!(run(home.path(), &cfg, &write).unwrap(), 0);
    assert_eq!(fs::read_to_string(&existing).unwrap(), before);

    let fresh = home.path().join("product/configuration/hosts/fresh.toml");
    let args = ["propose".into(), "fresh".into(), "--no-speed".into()];
    assert_eq!(run(home.path(), &cfg, &args).unwrap(), 0);
    assert!(!fresh.exists(), "printing alone writes nothing");
    let write = [
        "propose".into(),
        "fresh".into(),
        "--write".into(),
        "--no-speed".into(),
    ];
    assert_eq!(run(home.path(), &cfg, &write).unwrap(), 0);
    assert!(HostProfile::load(&fresh).is_ok());
    fs::write(&fresh, "host = \"fresh\"\n# mine\n").unwrap();
    assert_eq!(run(home.path(), &cfg, &write).unwrap(), 0);
    assert!(fs::read_to_string(&fresh).unwrap().contains("# mine"));
}
