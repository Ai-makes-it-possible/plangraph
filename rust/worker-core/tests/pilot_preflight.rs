#![cfg(target_os = "linux")]

use std::{
    fs,
    process::{Command, Output},
};

const CARDS: &str = "pilot:PILOT-1\npilot:PILOT-2\n";

/// Invoke the setup command at its public entry point.
fn setup(repo: &std::path::Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pg-pilot-preflight"))
        .env_clear()
        .arg("setup-repo")
        .arg(repo)
        .output()
        .unwrap()
}

/// A previous publication can leave the generated allowlist on its own.
#[test]
fn setup_reclaims_an_orphaned_allowlist() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let repo = root.path().join("repo");
    let allow = root.path().join("repo.cards.allow");
    fs::write(&allow, CARDS).unwrap();
    let out = setup(&repo);
    assert!(out.status.success(), "{:?}", out);
    assert!(repo.join(".git").is_dir());
    assert_eq!(fs::read_to_string(allow).unwrap(), CARDS);
}

/// A held directory lock refuses the other publisher without starting setup.
#[test]
fn setup_refuses_an_active_publisher() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let lock = fs::File::open(root.path()).unwrap();
    lock.try_lock().unwrap();
    let repo = root.path().join("repo");
    let out = setup(&repo);
    assert_eq!(out.status.code(), Some(2), "{:?}", out);
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .contains("REFUSE setup-repo "));
    assert!(!repo.exists());
    assert!(!root.path().join("repo.cards.allow").exists());
}

/// Checkout ancestry is checked before missing parent directories are created.
#[test]
fn refused_setup_does_not_create_parent_directories() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    fs::create_dir(root.path().join(".git")).unwrap();
    fs::create_dir_all(root.path().join("src/plangraph")).unwrap();
    fs::create_dir_all(root.path().join("rust/worker-core")).unwrap();
    fs::write(root.path().join("rust/worker-core/Cargo.toml"), "").unwrap();
    let missing = root.path().join("missing");
    let out = setup(&missing.join("subdir/repo"));
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        out.stdout,
        b"REFUSE setup-repo directory is inside checkout\n"
    );
    assert!(!missing.exists());
}

/// Refuse foreign and dangling allowlists, while publishing into an empty repository.
#[test]
fn setup_refusals() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let repo = root.path().join("repo");
    let allow = root.path().join("repo.cards.allow");
    let refuse = || assert_eq!(setup(&repo).status.code(), Some(2));
    fs::write(&repo, "not a directory").unwrap();
    refuse();
    fs::remove_file(&repo).unwrap();
    fs::create_dir(&repo).unwrap();
    fs::write(repo.join("foreign"), "retained").unwrap();
    refuse();
    fs::remove_file(repo.join("foreign")).unwrap();
    fs::write(&allow, "foreign").unwrap();
    refuse();
    assert_eq!(fs::read_to_string(&allow).unwrap(), "foreign");
    fs::remove_file(&allow).unwrap();
    std::os::unix::fs::symlink(root.path().join("missing"), &allow).unwrap();
    refuse();
    assert!(allow.is_symlink());
    fs::remove_file(&allow).unwrap();
    fs::write(&allow, CARDS).unwrap();
    assert!(setup(&repo).status.success());
    assert!(repo.join(".git").is_dir());
}

/// The pilot repository contains only its runnable check and has no configured remote.
#[test]
fn setup_creates_an_isolated_repo_without_a_remote() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let repo = root.path().join("new/parent/repo");
    assert!(setup(&repo).status.success());
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", root.path())
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        output.stdout
    };
    let remotes = git(&["remote"]);
    assert!(remotes.is_empty());
    assert_eq!(git(&["branch", "--show-current"]), b"main\n");
    assert_eq!(git(&["ls-files"]), b"check.sh\n");
    assert!(Command::new(repo.join("check.sh"))
        .status()
        .unwrap()
        .success());
    assert_eq!(
        fs::read_to_string(repo.with_extension("cards.allow")).unwrap(),
        CARDS
    );
}

/// CLI output identifies refused checks without printing setting values or child output.
#[test]
fn test_secret_absent_every_subcommand() {
    const SENTINEL: &str = "fixture-sensitive-input";
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let binary = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pg-pilot-preflight"));
        cmd.env_clear()
            .env("PG_BUILD_ID", format!("bad {SENTINEL}"));
        cmd
    };
    let preflight = binary().arg("preflight").output().unwrap();
    let repo = root.path().join("repo");
    assert!(setup(&repo).status.success());
    let db = root.path().join("db");
    fs::write(&db, b"").unwrap();
    let verify = binary()
        .args(["verify", "--repo"])
        .arg(repo)
        .arg("--temporal-db")
        .arg(db)
        .args(["--jail-bin", "/bin/true"])
        .output()
        .unwrap();
    for output in [&preflight, &verify] {
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stderr.is_empty());
        assert!(!String::from_utf8_lossy(&output.stdout).contains(SENTINEL));
    }
    assert!(String::from_utf8_lossy(&preflight.stdout).contains("REFUSE PG_BUILD_ID "));
    let verify = String::from_utf8(verify.stdout).unwrap();
    let mut lines = verify.lines();
    assert_eq!(lines.next(), Some("REFUSE persistence verification failed"));
    for stage in ["auth", "jail", "pins", "checks"] {
        assert_eq!(
            lines.next(),
            Some(format!("SKIP {stage} not run: persistence failed").as_str())
        );
    }
    assert_eq!(lines.next(), None);
}

/// Verify a successful preflight and the isolated refusal of each invalid input.
#[test]
fn preflight_reports_only_the_setting_that_failed() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let allowed = root.path().join("cards.allow");
    let unreadable = root.path().join("not-utf8");
    fs::write(&allowed, CARDS).unwrap();
    fs::write(&unreadable, [255]).unwrap();
    let preflight = |bad: Option<(&str, &std::ffi::OsStr)>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-pilot-preflight"));
        command
            .env_clear()
            .env("PG_DEPLOYMENT", "fixture")
            .env("PG_BUILD_ID", "fixture")
            .env("PG_CARD_ALLOWLIST", &allowed)
            .env("PG_JAIL_BIN", "/bin/true")
            .env("PG_HARNESS_VERSIONS", "fixture=1")
            .env("PG_KEEPER_TOKEN", "fixture-token")
            .env("PG_KEEPER_URL", "http://localhost:10000")
            .env("PG_TEMPORAL_ADDR", "localhost:10001")
            .env("PLANGRAPH_TEMPORAL_HTTP", "http://localhost:10002");
        if let Some((key, value)) = bad {
            command.env(key, value);
        }
        command.arg("preflight").output().unwrap()
    };
    let baseline = preflight(None);
    assert!(baseline.status.success(), "{baseline:?}");
    let baseline = String::from_utf8(baseline.stdout).unwrap();
    for (key, value) in [
        ("PG_BUILD_ID", std::ffi::OsStr::new("bad build")),
        ("PG_CARD_ALLOWLIST", unreadable.as_os_str()),
    ] {
        let output = preflight(Some((key, value)));
        assert_eq!(output.status.code(), Some(2));
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            stdout
                .lines()
                .filter(|line| line.starts_with("REFUSE "))
                .collect::<Vec<_>>(),
            [format!("REFUSE {key} missing, empty or malformed")]
        );
        for line in baseline
            .lines()
            .filter(|line| !line.starts_with(&format!("OK {key} ")))
        {
            assert!(stdout.lines().any(|actual| line == actual), "{stdout}");
        }
    }
}

/// Reject repeated path flags before attempting a persistence check.
#[test]
fn verify_refuses_a_duplicate_path_flag() {
    let output = Command::new(env!("CARGO_BIN_EXE_pg-pilot-preflight"))
        .env_clear()
        .args([
            "verify",
            "--repo",
            "first",
            "--repo",
            "second",
            "--temporal-db",
            "db",
            "--jail-bin",
            "jail",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(
        stdout.starts_with("REFUSE verify pg-pilot-preflight "),
        "{stdout}"
    );
}

const HARD_LINK_SENTENCE: &str =
    "Setup reports `REFUSE setup-repo publishing the allowlist requires hard links` when the filesystem cannot publish the allowlist.";

/// Require the complete hard-link refusal in the host setup guide.
fn has_hard_link_refusal(doc: &str) -> bool {
    doc.lines().any(|line| line == HARD_LINK_SENTENCE)
}

/// The guide must name the exact command refusal, even when it still mentions hard links elsewhere.
#[test]
fn test_setup_hardlink_requirement_documented() {
    let docs = include_str!("../../../docs/setup.md");
    assert!(
        has_hard_link_refusal(docs),
        "document the hard-link refusal"
    );
}
