//! Read-only checks against the released disk and WSL unit templates.
use super::{Step, Sys};
use crate::host_sync::{unit_env, wsl_guard};
use pg_worker_core::executable_test_support::write_executable_with_mode;
use std::{
    cell::{Cell, RefCell},
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
};

struct Host {
    root: tempfile::TempDir,
    repo: PathBuf,
    home: PathBuf,
    owner: Cell<u32>,
    guard_probes: Cell<usize>,
    notices: RefCell<Vec<String>>,
    hidden_environment: bool,
}

impl Sys for Host {
    fn run(&self, argv: &[&str]) -> Result<(bool, String), String> {
        panic!("read-only check invoked {argv:?}");
    }

    fn home(&self) -> PathBuf {
        self.home.clone()
    }

    fn system_root(&self) -> PathBuf {
        self.guard_probes.update(|n| n + 1);
        self.root.path().into()
    }

    fn system_file_uid(&self, _: &fs::Metadata) -> std::io::Result<u32> {
        self.guard_probes.update(|n| n + 1);
        Ok(self.owner.get())
    }

    fn read_guard_environment(&self, path: &Path) -> std::io::Result<String> {
        // Mode 000 must exercise the unprivileged failure even if tests run as root.
        if fs::metadata(path)?.permissions().mode() & 0o444 == 0 {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        fs::read_to_string(path)
    }

    fn check_notice(&self, notice: &str) {
        self.notices.borrow_mut().push(notice.into());
    }

    fn guard_environment_visible(&self, path: &Path) -> bool {
        !self.hidden_environment && crate::land::deploy_host_check::visible_guard_environment(path)
    }
}

impl Host {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        let home = root.path().join("home");
        let units = repo.join("deploy/systemd");
        fs::create_dir_all(&units).unwrap();
        fs::write(
            repo.join("deploy/manifest.toml"),
            include_bytes!("../../../../deploy/manifest.toml"),
        )
        .unwrap();
        let templates: [(&str, &[u8]); 4] = [
            (
                "pg-disk-hygiene.service",
                include_bytes!("../../../../deploy/systemd/pg-disk-hygiene.service"),
            ),
            (
                "pg-disk-hygiene.timer",
                include_bytes!("../../../../deploy/systemd/pg-disk-hygiene.timer"),
            ),
            (
                "pg-wsl-cache-guard.service",
                include_bytes!("../../../../deploy/systemd/pg-wsl-cache-guard.service"),
            ),
            (
                "pg-wsl-cache-guard.timer",
                include_bytes!("../../../../deploy/systemd/pg-wsl-cache-guard.timer"),
            ),
        ];
        for (unit, contents) in templates {
            fs::write(units.join(unit), contents).unwrap();
        }
        wsl_guard::install(24_576, &root.path().join("etc")).unwrap();
        let host = Self {
            root,
            repo,
            home,
            owner: Cell::new(0),
            guard_probes: Cell::new(0),
            notices: RefCell::default(),
            hidden_environment: false,
        };
        executable(&host.binary(), 0o755);
        host
    }

    fn binary(&self) -> PathBuf {
        self.root.path().join("usr/local/bin/pg-spawnd")
    }

    fn floor(&self) -> PathBuf {
        self.root.path().join("etc/plangraph/wsl-cache-guard.env")
    }

    fn check(&self, unit: &str) -> Vec<String> {
        Step {
            sys: self,
            repo: self.repo.clone(),
            rev: "fixture".into(),
        }
        .check(unit)
        .unwrap()
    }
}

fn executable(path: &Path, mode: u32) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    write_executable_with_mode(path, b"fixture release", mode);
}

#[test]
fn unreadable_guard_environment_is_not_reported_as_missing() {
    let host = Host::new();
    let floor = host.floor();
    fs::set_permissions(&floor, fs::Permissions::from_mode(0o000)).unwrap();
    let findings = host.check("pg-wsl-cache-guard.timer");
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        *host.notices.borrow(),
        ["/etc/plangraph/wsl-cache-guard.env: present, contents unreadable to this user"]
    );
}

#[test]
fn hidden_unreceipted_guard_environment_is_a_blocking_finding() {
    let mut host = Host::new();
    host.hidden_environment = true;
    fs::remove_file(
        host.root
            .path()
            .join("etc/systemd/system/pg-wsl-cache-guard.env-present"),
    )
    .unwrap();
    let floor = host.floor();
    let parent = floor.parent().unwrap();
    let parent_permissions = fs::metadata(parent).unwrap().permissions();
    fs::set_permissions(&floor, fs::Permissions::from_mode(0o000)).unwrap();
    fs::set_permissions(parent, fs::Permissions::from_mode(0o000)).unwrap();
    let findings = host.check("pg-wsl-cache-guard.timer");
    fs::set_permissions(parent, parent_permissions).unwrap();
    assert_eq!(
        findings,
        ["UNVERIFIED file /etc/plangraph/wsl-cache-guard.env"]
    );
    assert_eq!(
        crate::land::cli::result_exit_code(Some("deploy-host"), &findings),
        1
    );
    assert!(host.notices.borrow().is_empty());
}

#[test]
fn guard_installer_receipt_proves_presence_through_a_private_directory() {
    let host = Host::new();
    let floor = host.floor();
    let parent = floor.parent().unwrap();
    let parent_permissions = fs::metadata(parent).unwrap().permissions();
    fs::set_permissions(&floor, fs::Permissions::from_mode(0o000)).unwrap();
    fs::set_permissions(parent, fs::Permissions::from_mode(0o000)).unwrap();
    let findings = host.check("pg-wsl-cache-guard.service");
    fs::set_permissions(parent, parent_permissions).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert!(wsl_guard::environment_receipt(
        &host.root.path().join("etc"),
        &floor,
        |_| Ok(0)
    ));
    assert!(!wsl_guard::environment_receipt(
        &host.root.path().join("etc"),
        &floor,
        |_| Ok(1000)
    ));
    assert!(host.notices.borrow()[0].contains("present, contents unreadable to this user"));
}

#[test]
fn released_disk_and_guard_units_are_checkable_on_fixture_host() {
    let host = Host::new();
    let config = host.home.join(".config/plangraph");
    let checkout = host.home.join("code/plangraph");
    let worktrees = checkout.join(".claude/worktrees");
    fs::create_dir_all(&worktrees).unwrap();
    unit_env::install("disk-hygiene", &host.home, &[]).unwrap();
    executable(&host.home.join(".local/bin/pg-disk-hygiene"), 0o755);
    let pins = config.join("pins.json");
    fs::write(&pins, "{}").unwrap();
    let service_env = config.join("disk-hygiene-service.env");
    let legacy_env = config.join("disk-hygiene.env");
    fs::write(&legacy_env, "PG_PINS=/missing-fixture-pins\n").unwrap();
    assert!(host.check("pg-disk-hygiene.timer").is_empty());

    fs::rename(&service_env, &legacy_env).unwrap();
    fs::write(
        config.join("host-link.env"),
        "PG_REPO=/missing-fixture-checkout\nPG_PINS=/missing-fixture-pins\n",
    )
    .unwrap();
    unit_env::install("disk-hygiene", &host.home, &[]).unwrap();
    assert!(!service_env.exists());
    assert!(host.check("pg-disk-hygiene.service").is_empty());
    assert_eq!(host.guard_probes.get(), 0);

    let findings = host.check("pg-wsl-cache-guard.timer");
    assert!(findings.is_empty(), "{findings:?}");
    assert!(host.guard_probes.get() > 0);
    assert_eq!(
        fs::read_to_string(host.floor()).unwrap(),
        "PG_WSL_FREE_MB=24576\n"
    );
}

#[test]
fn guard_dry_run_refuses_a_wrong_owner_or_missing_floor() {
    let host = Host::new();
    fs::remove_file(host.floor()).unwrap();
    assert_eq!(
        host.check("pg-wsl-cache-guard.timer"),
        [
            "MISSING env PG_WSL_FREE_MB",
            "MISSING file /etc/plangraph/wsl-cache-guard.env",
        ]
    );
    for value in [
        "",
        "PG_WSL_FREE_MB=0",
        "PG_WSL_FREE_MB=-1",
        "PG_WSL_FREE_MB=bad",
        "PG_WSL_FREE_MB=18446744073709551616",
    ] {
        fs::write(host.floor(), value).unwrap();
        assert_eq!(
            host.check("pg-wsl-cache-guard.timer"),
            ["MISSING env PG_WSL_FREE_MB"],
            "{value}"
        );
        assert_eq!(fs::read_to_string(host.floor()).unwrap(), value);
    }
    fs::write(host.floor(), "PG_WSL_FREE_MB='24576'\n").unwrap();
    let invalid = ["MISSING binary /usr/local/bin/pg-spawnd"];
    host.owner.set(1000);
    assert_eq!(host.check("pg-wsl-cache-guard.timer"), invalid);
    host.owner.set(0);

    let binary = host.binary();
    for mode in [0o775, 0o757, 0o644] {
        executable(&binary, mode);
        assert_eq!(
            host.check("pg-wsl-cache-guard.service"),
            invalid,
            "{mode:o}"
        );
    }
    fs::remove_file(&binary).unwrap();
    assert_eq!(host.check("pg-wsl-cache-guard.service"), invalid);
    fs::create_dir(&binary).unwrap();
    assert_eq!(host.check("pg-wsl-cache-guard.service"), invalid);
    fs::remove_dir(&binary).unwrap();
    let destination = host.root.path().join("other-release");
    executable(&destination, 0o755);
    symlink(destination, &binary).unwrap();
    assert_eq!(host.check("pg-wsl-cache-guard.timer"), invalid);
}

#[test]
fn other_system_families_keep_the_generic_prerequisites() {
    let host = Host::new();
    let binary = host.root.path().join("live-probe");
    fs::write(
        host.repo
            .join("deploy/systemd/pg-live-probe-fixture.service"),
        format!("[Service]\nExecStart={} run\n", binary.display()),
    )
    .unwrap();
    let manifest = host.repo.join("deploy/manifest.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        manifest,
        format!("{text}\n[[unit]]\nname = 'pg-live-probe-fixture'\nfiles = ['pg-live-probe-fixture.service']\nscope = 'system'\nhosts = ['all']\nfirst_run = 'fixture'\n"),
    ).unwrap();
    assert_eq!(
        host.check("pg-live-probe-fixture.service"),
        [format!("MISSING binary {}", binary.display())]
    );
    executable(&binary, 0o777);
    assert!(host.check("pg-live-probe-fixture.service").is_empty());
    assert_eq!(host.guard_probes.get(), 0);
}
