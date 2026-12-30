use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const READINESS: &str = env!("CARGO_BIN_EXE_pg-host-readiness");
const CODEX: &str = env!("CARGO_BIN_EXE_readiness_probe_fixture");
const ENABLE: &str = "PLANGRAPH_NATIVE_WRITER_READ_DENIAL";
const MARKER: &[u8] = b"plangraph disposable read-denial marker\n";

struct Fixture {
    root: tempfile::TempDir,
    project: PathBuf,
    config: PathBuf,
    marker: PathBuf,
}

impl Fixture {
    /// Keep the account, checkout and all settings synthetic.
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let config = root.path().join(".config/plangraph");
        let marker = config.join("plangraph-denial-probe/marker");
        #[cfg(unix)]
        {
            let target = root.path().join("actual-config");
            fs::create_dir(&target).unwrap();
            fs::create_dir(config.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(target, &config).unwrap();
        }
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::create_dir_all(project.join("real-codex")).unwrap();
        fs::write(
            config.join("site.toml"),
            "[keeper.profiles.reader]\ntoken_file = 'principal-stand-in'\n",
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("real-codex", project.join("linked-codex")).unwrap();
        let fixture = Self {
            root,
            project,
            config,
            marker,
        };
        assert!(fixture
            .command("git")
            .current_dir(&fixture.project)
            .args(["init", "-q", "--template="])
            .status()
            .unwrap()
            .success());
        fixture
    }

    /// Build a sandbox command with fixture-only settings.
    fn command(&self, executable: &str) -> Command {
        let mut command = Command::new(executable);
        command
            .env_clear()
            .envs(
                ["PATH", "SystemRoot", "ComSpec"]
                    .into_iter()
                    .filter_map(|key| std::env::var_os(key).map(|value| (key, value))),
            )
            .env("HOME", self.root.path())
            .env("USERPROFILE", self.root.path())
            .env("TMP", self.root.path())
            .env("TEMP", self.root.path())
            .env("TMPDIR", self.root.path())
            .env(
                "CODEX_HOME",
                if cfg!(unix) {
                    "linked-codex"
                } else {
                    "real-codex"
                },
            )
            .env("PG_CONFIG", "selected-reader")
            .env(ENABLE, "1")
            .current_dir(self.root.path());
        command
    }

    /// Invoke the installed explicit readiness entry point.
    fn explicit(&self, boundary: &Path) -> Command {
        let mut command = self.command(READINESS);
        command
            .args(["--credential-probe", "--codex", CODEX, "--project"])
            .arg(&self.project)
            .arg("--scratch-root")
            .arg(self.root.path())
            .env("FIXTURE_BOUNDARY", boundary)
            .env("FIXTURE_PROJECT", &self.project);
        command
    }
}

/// The whole config directory rule covers an unlisted marker, with a readable control.
#[test]
fn explicit_probe_checks_read_outcomes_and_marker_identity() {
    let fixture = Fixture::new();
    for (behavior, reason) in [
        ("denied", ""),
        ("readable", "did not refuse"),
        ("control", "readable control"),
        ("removed", "marker was removed, unreadable or replaced"),
        ("replaced", "marker was removed, unreadable or replaced"),
    ] {
        fs::write(&fixture.marker, MARKER).unwrap();
        let output = fixture
            .explicit(&fixture.config)
            .env("FIXTURE_BEHAVIOR", behavior)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            reason.is_empty(),
            "{behavior}: {output:?}"
        );
        if reason.is_empty() {
            assert_eq!(
                output.stdout,
                b"CONFIG-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED\n"
            );
        } else {
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(reason),
                "{output:?}"
            );
        }
    }
    assert!(!fixture
        .explicit(&fixture.config)
        .env_remove(ENABLE)
        .output()
        .unwrap()
        .status
        .success());
    let output = fixture
        .explicit(&fixture.config)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--json"),
        "{output:?}"
    );
}

/// A configured marker is required only in the explicit command.
#[test]
fn ordinary_sandbox_and_checkout_probes_ignore_missing_configured_marker() {
    let fixture = Fixture::new();
    let boundary = fixture.root.path().join("plangraph-denial-probe");
    let policy = fixture.root.path().join("probe-site.toml");
    fs::create_dir(&boundary).unwrap();
    fs::write(&policy, "[keeper.profiles.reader]\ntoken_file = 'principal-stand-in'\n[sandbox]\nadditional_read_bans = ['~/plangraph-denial-probe']\n").unwrap();
    let explicit = || {
        let mut command = fixture.explicit(&boundary);
        command.env("PLANGRAPH_SITE_CONFIG", &policy);
        command
    };
    let output = explicit().output().unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("marker"),
        "{output:?}"
    );
    fs::write(boundary.join("marker"), MARKER).unwrap();
    let output = explicit()
        .env("FIXTURE_BEHAVIOR", "denied")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    fs::remove_file(boundary.join("marker")).unwrap();
    let output = fixture
        .command(CODEX)
        .args(["ordinary", READINESS])
        .arg(fixture.root.path())
        .env("PLANGRAPH_SITE_CONFIG", &policy)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// Both a selected missing source and a dangling default source refuse before launch.
#[test]
fn refuses_unresolved_site_policy() {
    let fixture = Fixture::new();
    let missing = fixture.root.path().join("missing.toml");
    let check = |mut command: Command| {
        let output = command.output().unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("credential denial site settings unavailable"),
            "{output:?}"
        );
    };
    let mut selected = fixture.explicit(&fixture.config);
    selected.env("PLANGRAPH_SITE_CONFIG", &missing);
    check(selected);
    #[cfg(unix)]
    {
        let default = fixture.config.join("site.toml");
        fs::remove_file(&default).unwrap();
        std::os::unix::fs::symlink(&missing, &default).unwrap();
        check(fixture.explicit(&fixture.config));
        fs::remove_file(default).unwrap();
        let dangling = fixture.root.path().join("dangling-selector");
        std::os::unix::fs::symlink(&missing, &dangling).unwrap();
        let output = fixture
            .explicit(&fixture.config)
            .env("PG_TOKEN_FILE", dangling)
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("unresolved credential denial path"),
            "{output:?}"
        );
    }
}
