use super::*;
use pg_worker_core::executable_test_support::write_script;
use std::os::unix::fs::{symlink, PermissionsExt};

const FIXTURE_SECRET: &str = "pilot-fixture-private";

struct Fixture {
    root: tempfile::TempDir,
    settings: Settings,
    jail: PathBuf,
    repo: PathBuf,
    db: PathBuf,
}

impl Fixture {
    /// Supply an isolated HOME and the minimum valid pilot inputs.
    fn new() -> Self {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let home = root.path().join("home");
        fs::create_dir(&home).unwrap();
        let jail = write_script(root.path(), "helper", "#!/bin/sh\necho 'helper 1.0'\n");
        let allow = root.path().join("cards.allow");
        fs::write(&allow, setup::CARDS).unwrap();
        let db = root.path().join("temporal.db");
        fs::write(&db, "").unwrap();
        let repo = root.path().join("repo");
        let path = format!("{}:/usr/bin:/bin", root.path().display());
        let settings = [
            ("HOME", home.as_os_str()),
            ("PATH", OsStr::new(&path)),
            ("GIT_CONFIG_NOSYSTEM", OsStr::new("1")),
            ("GIT_CONFIG_GLOBAL", OsStr::new("/dev/null")),
            (
                "PLANGRAPH_TEMPORAL_HTTP",
                OsStr::new("http://temporal.example.invalid:8233"),
            ),
            (
                "PG_KEEPER_URL",
                OsStr::new("https://keeper.example.invalid"),
            ),
            ("PG_KEEPER_TOKEN", OsStr::new(FIXTURE_SECRET)),
            ("PG_JAIL_BIN", jail.as_os_str()),
            ("PG_HARNESS_VERSIONS", OsStr::new("helper=1.0")),
            ("PG_DEPLOYMENT", OsStr::new("pilot")),
            ("PG_BUILD_ID", OsStr::new("pilot-build")),
            ("PG_CARD_ALLOWLIST", allow.as_os_str()),
            (
                "PG_TEMPORAL_ADDR",
                OsStr::new("temporal.example.invalid:7233"),
            ),
        ]
        .map(|(key, value)| (key.into(), value.to_owned()))
        .into();
        Self {
            root,
            settings,
            jail,
            repo,
            db,
        }
    }

    /// Exercise real auth, jail, pin and check probes with an injected persistence result.
    fn verify(&self) -> bool {
        verify(&self.settings, &self.db, &self.jail, &self.repo, |_| true)
    }

    /// Update one setting without mutating process-global state.
    fn set(&mut self, key: &str, value: impl Into<OsString>) {
        self.settings.insert(key.into(), value.into());
    }
}

/// Match both identity checks performed by the worker before it starts.
#[test]
fn round2_preflight_requires_temporal_identity() {
    assert!(validation::REQUIRED.contains(&"PG_DEPLOYMENT"));
}

/// Reject identities which the Temporal worker rejects before connecting.
#[test]
fn round2_preflight_rejects_leading_punctuation() {
    let mut fixture = Fixture::new();
    for key in ["PG_DEPLOYMENT", "PG_BUILD_ID"] {
        let previous = fixture.settings.remove(OsStr::new(key)).unwrap();
        assert!(!validation::valid_setting(&fixture.settings, key));
        for bad in [".build", "_build", "-build"] {
            fixture.set(key, bad);
            assert!(!validation::valid_setting(&fixture.settings, key), "{key}");
        }
        fixture.set(key, previous);
    }
}

/// Exercise missing and malformed variants for each required setting.
#[test]
fn test_env_refusal() {
    let fixture = Fixture::new();
    for key in validation::REQUIRED {
        assert!(validation::valid_setting(&fixture.settings, key), "{key}");
        let mut settings = fixture.settings.clone();
        settings.remove(OsStr::new(key));
        assert!(!validation::valid_setting(&settings, key), "{key}");
        for malformed in ["", "bad\nvalue"] {
            settings.insert(key.into(), malformed.into());
            assert!(!validation::valid_setting(&settings, key), "{key}");
        }
    }
}

/// Validate the field-specific URL, name, path and pin restrictions.
#[test]
fn test_malformed_values() {
    let mut fixture = Fixture::new();
    for (key, malformed) in [
        ("PLANGRAPH_TEMPORAL_HTTP", "ftp://example.invalid"),
        ("PG_KEEPER_URL", "http://example.invalid:invalid"),
        ("PG_KEEPER_URL", "https://user@example.invalid"),
        ("PG_KEEPER_URL", "https:///example.invalid"),
        ("PG_KEEPER_URL", "https://example.invalid/#fragment"),
        ("PG_TEMPORAL_ADDR", "example.invalid:0"),
        ("PG_JAIL_BIN", "helper"),
        ("PG_CARD_ALLOWLIST", "/nonexistent/cards"),
        ("PG_BUILD_ID", "bad build"),
        ("PG_HARNESS_VERSIONS", "helper"),
        ("PG_HARNESS_VERSIONS", "helper="),
        ("PG_HARNESS_VERSIONS", "helper=one=two"),
        ("PG_HARNESS_VERSIONS", "helper=one,helper=two"),
        ("PG_HARNESS_VERSIONS", "!bad=one"),
    ] {
        fixture.set(key, malformed);
        assert!(!validation::valid_setting(&fixture.settings, key), "{key}");
    }
}

/// The same UTF-8 and pilot-key checks govern preflight and verification.
#[test]
fn test_allowlist_content() {
    let fixture = Fixture::new();
    setup::setup_repo(&fixture.repo, &fixture.settings).unwrap();
    let path = setting(&fixture.settings, "PG_CARD_ALLOWLIST");
    let oversized = "pilot:PILOT-1\n".repeat(21);
    for malformed in [
        b"".as_slice(),
        b"# comment\n",
        b"production:OTHER\n",
        b"pilot:PILOT-x\n",
        oversized.as_bytes(),
        &[255],
    ] {
        fs::write(path, malformed).unwrap();
        assert!(!validation::valid_setting(
            &fixture.settings,
            "PG_CARD_ALLOWLIST"
        ));
        assert!(!fixture.verify());
    }
    fs::write(path, "# alternate allowlist\npilot:PILOT-8\n").unwrap();
    assert!(fixture.verify());
}

/// Prioritize PG_TOKEN_FILE and require an absolute, regular private file.
#[test]
fn test_file_only_credentials() {
    let mut fixture = Fixture::new();
    setup::setup_repo(&fixture.repo, &fixture.settings).unwrap();
    fixture.settings.remove(OsStr::new("PG_KEEPER_TOKEN"));
    let token = fixture.root.path().join("token");
    fixture.set("PG_TOKEN_FILE", token.as_os_str());
    assert!(!fixture.verify());
    for (text, mode) in [
        ("", 0o600),
        ("bad value", 0o600),
        (FIXTURE_SECRET, 0o644),
        (FIXTURE_SECRET, 0o600),
    ] {
        fs::write(&token, text).unwrap();
        if mode == 0o600 {
            fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
        } else {
            fs::set_permissions(&token, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let expected = text == FIXTURE_SECRET && mode == 0o600;
        assert_eq!(
            validation::valid_setting(&fixture.settings, "PG_KEEPER_TOKEN"),
            expected
        );
        assert_eq!(fixture.verify(), expected);
    }
}

/// Only persistent filesystems qualify, and a bind overmount wins.
#[test]
fn test_mount_types() {
    for filesystem in [
        "overlay",
        "9p",
        "fuse.sshfs",
        "tmpfs",
        "ramfs",
        "nfs",
        "ext4",
    ] {
        let row = format!("1 0 8:1 / /pilot\\040db rw - {filesystem} /dev/example rw");
        assert_eq!(
            validation::persistent_mount(Path::new("/pilot db/db"), &row),
            filesystem == "ext4"
        );
    }
    let ext = "1 0 8:1 / /pilot rw - ext4 /dev/example rw\n";
    let tmp = "2 1 0:1 / /pilot rw - tmpfs tmpfs rw\n";
    assert!(!validation::persistent_mount(
        Path::new("/pilot/db"),
        &[ext, tmp].concat()
    ));
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let db = dir.path().join("db");
    fs::write(&db, "").unwrap();
    let alias = dir.path().join("alias");
    symlink(&db, &alias).unwrap();
    assert!(!validation::persistent(&alias));
}

/// Check subprocess failures stop verification and leave later programs unrun.
#[test]
fn test_verify_failures() {
    let mut fixture = Fixture::new();
    setup::setup_repo(&fixture.repo, &fixture.settings).unwrap();
    assert!(fixture.verify());
    let marker = fixture.root.path().join("marker");
    write_script(
        &fixture.repo,
        "check.sh",
        &format!("#!/bin/sh\n: > '{}'\n", marker.display()),
    );
    assert!(!verify(
        &fixture.settings,
        &fixture.db,
        &fixture.jail,
        &fixture.repo,
        |_| false
    ));
    fixture.set("PG_KEEPER_TOKEN", "");
    assert!(!fixture.verify());
    fixture.set("PG_KEEPER_TOKEN", FIXTURE_SECRET);
    fs::set_permissions(&fixture.jail, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!fixture.verify());
    write_script(
        fixture.root.path(),
        "helper",
        "#!/bin/sh\necho 'helper 1.0'\n",
    );
    fixture.set("PG_HARNESS_VERSIONS", "helper=2.0");
    assert!(!fixture.verify());
    fixture.set("PG_HARNESS_VERSIONS", "absentpilothelper=one");
    assert!(!fixture.verify());
    assert!(!marker.exists());
    fixture.set("PG_HARNESS_VERSIONS", "helper=1.0");
    write_script(&fixture.repo, "check.sh", "#!/bin/sh\nexit 1\n");
    assert!(!fixture.verify());
    fs::remove_file(fixture.repo.join("check.sh")).unwrap();
    assert!(!fixture.verify());
    assert!(!git_auth(fixture.root.path(), &fixture.settings));
}

/// Auth refuses helpers and remotes from operator Git config sources.
#[test]
fn test_auth_config_sources() {
    for source in ["global", "system", "count", "xdg", "home", "local"] {
        for (key, content) in [
            ("credential.helper", "[credential]\nhelper = false\n"),
            ("remote.origin.url", "[remote \"origin\"]\nurl = disabled\n"),
        ] {
            let mut fixture = Fixture::new();
            setup::setup_repo(&fixture.repo, &fixture.settings).unwrap();
            let config = fixture.root.path().join("auth.config");
            fs::write(&config, content).unwrap();
            match source {
                "global" => fixture.set("GIT_CONFIG_GLOBAL", config.as_os_str()),
                "system" => {
                    fixture.settings.remove(OsStr::new("GIT_CONFIG_NOSYSTEM"));
                    fixture.set("GIT_CONFIG_SYSTEM", config.as_os_str());
                }
                "count" => {
                    fixture.set("GIT_CONFIG_COUNT", "1");
                    fixture.set("GIT_CONFIG_KEY_0", key);
                    fixture.set("GIT_CONFIG_VALUE_0", "false");
                }
                "xdg" => {
                    fixture.settings.remove(OsStr::new("GIT_CONFIG_GLOBAL"));
                    let xdg = fixture.root.path().join("xdg");
                    fs::create_dir_all(xdg.join("git")).unwrap();
                    fs::rename(&config, xdg.join("git/config")).unwrap();
                    fixture.set("XDG_CONFIG_HOME", xdg);
                }
                "home" => {
                    fixture.settings.remove(OsStr::new("GIT_CONFIG_GLOBAL"));
                    fs::rename(&config, fixture.root.path().join("home/.gitconfig")).unwrap();
                }
                _ => {
                    use std::io::Write;
                    let mut local = fs::OpenOptions::new()
                        .append(true)
                        .open(fixture.repo.join(".git/config"))
                        .unwrap();
                    write!(local, "{content}").unwrap();
                }
            }
            assert!(!fixture.verify(), "{key} from {source}");
        }
    }
}

/// A non-auth child receives a writable isolated HOME that is cleaned even after replacement.
#[test]
fn test_child_home_cleanup() {
    let fixture = Fixture::new();
    let target = fixture.root.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("marker"), "").unwrap();
    for action in [
        "rmdir \"$HOME\"",
        "chmod 555 \"$HOME\"",
        "rmdir \"$HOME\"; ln -s \"$1\" \"$HOME\"",
    ] {
        let script = format!("set -eu; : > \"$HOME/writable\"; rm \"$HOME/writable\"; printf '%s\\n' \"$HOME\"; test -z \"${{PG_KEEPER_TOKEN-}}${{PG_TOKEN_FILE-}}\"; {action}; exit 7");
        let result = private_command(
            "/bin/sh",
            &["-c", &script, "fixture", target.to_str().unwrap()],
            None,
            &fixture.settings,
        )
        .unwrap();
        let home = Path::new(std::str::from_utf8(&result.stdout).unwrap().trim());
        assert_ne!(home, fixture.root.path().join("home"));
        assert_eq!(cleanup_guard(result.status.code(), home), Ok(()));
        assert!(target.join("marker").is_file());
    }
}

/// Settings in the pilot preflight are also represented in the worker and keeper entry points.
#[test]
fn test_name_parity() {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sources = [
        "rust/worker/src/bin/worker.rs",
        "rust/worker/src/harness.rs",
        "rust/worker/src/buildid.rs",
        "rust/worker-core/src/card_allowlist.rs",
        "src/plangraph/inbox/temporal_signal.py",
    ]
    .map(|path| fs::read_to_string(checkout.join(path)).unwrap())
    .join("\n");
    for key in validation::REQUIRED {
        assert!(sources.contains(key), "{key}");
    }
}

/// Detect a retained HOME at its original path, including a dangling symlink.
fn cleanup_guard(exit_code: Option<i32>, home: &Path) -> Result<(), &'static str> {
    if exit_code != Some(7) {
        return Err("expected child exit code 7");
    }
    if !home
        .symlink_metadata()
        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    {
        return Err("child HOME was retained");
    }
    Ok(())
}

/// An unrelated child exit cannot stand in for exercising the cleanup branch.
#[test]
fn test_cleanup_meta_test_rejects_unrelated_returncode() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let home = root.path().join("home");
    for action in ["chmod", "symlink"] {
        if action == "chmod" {
            fs::create_dir(&home).unwrap();
        } else {
            symlink(root.path().join("missing"), &home).unwrap();
        }
        assert_eq!(
            cleanup_guard(Some(0), &home),
            Err("expected child exit code 7")
        );
        assert_eq!(
            cleanup_guard(Some(7), &home),
            Err("child HOME was retained")
        );
        if action == "chmod" {
            fs::remove_dir(&home).unwrap();
        } else {
            fs::remove_file(&home).unwrap();
        }
        assert_eq!(cleanup_guard(Some(7), &home), Ok(()));
    }
}
