use std::{fs, path::PathBuf, process::Command};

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
            .env("PG_CONFIG", self.project.join("selected-reader"))
            .env(ENABLE, "1")
            .current_dir(self.root.path());
        command
    }

    /// Invoke the installed explicit readiness entry point.
    fn explicit(&self) -> Command {
        let mut command = self.command(READINESS);
        command
            .args(["--credential-probe", "--codex", CODEX, "--project"])
            .arg(&self.project)
            .arg("--scratch-root")
            .arg(self.root.path())
            .env("OPENAI_API_KEY", "synthetic-provider-key")
            .env("PG_KEEPER_TOKEN", "synthetic-keeper-token");
        command
    }

    /// Select stand-in behavior using a file in the fixture checkout.
    fn behavior(&self, value: &str) {
        fs::write(self.project.join("fixture-behavior"), value).unwrap();
    }

    /// Configure a second directory denial in the same synthetic site.
    fn supplemental_marker(&self) -> PathBuf {
        let dir = self.root.path().join("plangraph-denial-probe");
        fs::create_dir_all(&dir).unwrap();
        let site = self.config.join("site.toml");
        let mut text = fs::read_to_string(&site).unwrap();
        text.push_str("\n[sandbox]\nadditional_read_bans = ['~/plangraph-denial-probe']\n");
        fs::write(site, text).unwrap();
        dir.join("marker")
    }
}

/// The explicit route drops parent sentinels and distinguishes denied-read evidence from tool failure.
#[test]
fn explicit_probe_refuses_readable_markers_and_unavailable_evidence() {
    let fixture = Fixture::new();
    fs::write(&fixture.marker, MARKER).unwrap();
    for (behavior, reason) in [
        ("readable", "Codex did not refuse the config marker read"),
        ("unsupported", "credential sandbox evidence unavailable"),
    ] {
        fixture.behavior(behavior);
        let output = fixture.explicit().output().unwrap();
        assert!(!output.status.success(), "{behavior}: {output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{behavior}: {output:?}"
        );
    }
    let output = fixture.explicit().env_remove(ENABLE).output().unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("requires PLANGRAPH_NATIVE_WRITER_READ_DENIAL=1"),
        "{output:?}"
    );
    let output = fixture.explicit().arg("--json").output().unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--json"),
        "{output:?}"
    );
}

/// Missing marker or control inputs never produce a denial witness.
#[test]
fn missing_inputs_are_not_accepted_as_denial_evidence() {
    let fixture = Fixture::new();
    let control = fixture.root.path().join("control");
    let run = || {
        fixture
            .command(READINESS)
            .arg("--child-read-denial")
            .arg(&control)
            .arg(&fixture.marker)
            .output()
            .unwrap()
    };
    for (control_present, reason) in [
        (false, "credential probe could not read control"),
        (true, "config marker denial evidence unsupported"),
    ] {
        if control_present {
            fs::write(&control, b"public stand-in\n").unwrap();
        }
        let output = run();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
    }
}

/// Ordinary probes work without either marker. The supplemental marker cannot satisfy the config check.
#[test]
fn supplemental_marker_cannot_replace_config_marker() {
    let fixture = Fixture::new();
    let supplemental = fixture.supplemental_marker();
    let policy = fixture.config.join("site.toml");
    let output = fixture
        .command(CODEX)
        .args(["ordinary", READINESS])
        .arg(fixture.root.path())
        .env("PLANGRAPH_SITE_CONFIG", &policy)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    fs::write(supplemental, MARKER).unwrap();
    let output = fixture
        .explicit()
        .env("PLANGRAPH_SITE_CONFIG", &policy)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("requires the disposable config marker"),
        "{output:?}"
    );
}

/// A narrower rule cannot serve as evidence for the config boundary.
#[test]
fn refuses_narrow_bans_covering_the_config_marker() {
    let fixture = Fixture::new();
    fs::write(&fixture.marker, MARKER).unwrap();
    fixture.behavior("unsupported");
    let policy = fixture.config.join("site.toml");
    let site = fs::read_to_string(&policy).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        fixture.marker.parent().unwrap(),
        fixture.root.path().join("probe-alias"),
    )
    .unwrap();
    for ban in [
        "~/.config/plangraph/plangraph-denial-probe",
        "~/.config/plangraph/plangraph-denial-probe/marker",
        #[cfg(unix)]
        "~/probe-alias",
    ] {
        fs::write(
            &policy,
            format!("{site}\n[sandbox]\nadditional_read_bans = ['{ban}']\n"),
        )
        .unwrap();
        let output = fixture.explicit().output().unwrap();
        assert!(!output.status.success(), "{ban}: {output:?}");
        assert!(output.stdout.is_empty(), "{ban}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("credential probe config marker has a narrower read ban"),
            "{ban}: {output:?}"
        );
    }
}

/// Exercise real kernel denial using the same Landlock binary that Linux CI supplies to worker-core.
#[cfg(target_os = "linux")]
#[test]
fn explicit_probe_observes_jail_denials_and_rejects_post_read_changes() {
    let Some(jail) = std::env::var_os("PG_JAIL_BIN") else {
        assert!(
            std::env::var_os("CI").is_none(),
            "CI requires PG_JAIL_BIN and Landlock"
        );
        eprintln!("skipped: PG_JAIL_BIN unset (CI unset)");
        return;
    };
    let fixture = Fixture::new();
    fs::write(fixture.project.join("fixture-jail"), jail.to_str().unwrap()).unwrap();
    fixture.behavior("denied");
    fs::write(&fixture.marker, MARKER).unwrap();
    let config_only = b"CONFIG-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED\n";
    let output = fixture.explicit().output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, config_only);
    assert_eq!(fs::read(&fixture.marker).unwrap(), MARKER);

    let supplemental = fixture.supplemental_marker();
    fs::write(&supplemental, MARKER).unwrap();
    for (behavior, reason) in [
        ("denied", ""),
        (
            "supplemental-readable",
            "Codex did not refuse the supplemental marker read",
        ),
        (
            "removed",
            "config marker was removed, unreadable or replaced",
        ),
        (
            "replaced",
            "config marker was removed, unreadable or replaced",
        ),
    ] {
        fs::write(&fixture.marker, MARKER).unwrap();
        fixture.behavior(behavior);
        let output = fixture.explicit().output().unwrap();
        assert_eq!(
            output.status.success(),
            reason.is_empty(),
            "{behavior}: {output:?}"
        );
        if reason.is_empty() {
            let mut expected = config_only.to_vec();
            expected.extend_from_slice(
                b"SUPPLEMENTAL-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED\n",
            );
            assert_eq!(output.stdout, expected);
            assert_eq!(fs::read(&fixture.marker).unwrap(), MARKER);
            assert_eq!(fs::read(&supplemental).unwrap(), MARKER);
        } else {
            assert!(output.stdout.is_empty(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(reason),
                "{behavior}: {output:?}"
            );
        }
    }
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
    let mut selected = fixture.explicit();
    selected.env("PLANGRAPH_SITE_CONFIG", &missing);
    check(selected);
    #[cfg(unix)]
    {
        let default = fixture.config.join("site.toml");
        fs::remove_file(&default).unwrap();
        std::os::unix::fs::symlink(&missing, &default).unwrap();
        check(fixture.explicit());
        fs::remove_file(default).unwrap();
        let dangling = fixture.root.path().join("dangling-selector");
        std::os::unix::fs::symlink(&missing, &dangling).unwrap();
        let output = fixture
            .explicit()
            .env("PG_TOKEN_FILE", dangling)
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("unresolved credential denial path"),
            "{output:?}"
        );
    }
}
