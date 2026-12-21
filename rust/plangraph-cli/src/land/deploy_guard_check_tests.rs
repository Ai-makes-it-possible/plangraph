//! Read-only checks against the released disk and WSL unit templates.
use super::{Step, Sys};
use crate::host_sync::{unit_env, wsl_guard};
use std::{
    cell::Cell,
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

    fn guard_binary_uid(&self, _: &fs::Metadata) -> std::io::Result<u32> {
        self.guard_probes.update(|n| n + 1);
        Ok(self.owner.get())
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
    fs::write(path, b"fixture release").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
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

    fs::copy(&service_env, &legacy_env).unwrap();
    fs::remove_file(&service_env).unwrap();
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
