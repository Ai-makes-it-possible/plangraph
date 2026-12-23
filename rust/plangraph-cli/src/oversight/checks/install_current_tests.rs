use super::*;
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::probe::SystemProbe;
use std::collections::BTreeSet;
use std::process::Command;

fn git(repo: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    pg_worker_core::host_command::isolate_git(&mut command);
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let output = command.current_dir(repo).args(identity).args(args).output();
    assert!(output.unwrap().status.success(), "{args:?}");
}

fn publish(repo: &Path, source: &str) {
    std::fs::write(repo.join("rust/main.rs"), source).unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", source]);
    git(repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
}

fn observe(home: &Path) -> Result<Observation, String> {
    let config = Config::parse(BUILTIN).unwrap();
    let check = config.check.iter().find(|row| row.id == ID).unwrap();
    let env = Default::default();
    let probe = SystemProbe {
        env: Default::default(),
    };
    let roles = BTreeSet::new();
    let ctx = Context {
        check,
        config: &config,
        probe: &probe,
        env: &env,
        home,
        host: "build",
        roles: &roles,
        prior: Value::Null,
        now: 0,
        heartbeat_age: None,
    };
    evaluate(&ctx)
}

/// A host that installed pg-spawnd from the checkout's first main revision.
fn installed() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let repo = home.path().join("code/plangraph");
    std::fs::create_dir_all(repo.join("rust")).unwrap();
    std::fs::create_dir_all(repo.join("deploy")).unwrap();
    std::fs::write(repo.join("deploy/manifest.toml"), "").unwrap();
    git(&repo, &["init", "-qb", "main"]);
    publish(&repo, "one");
    let bin = home.path().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pg-spawnd"), "program one").unwrap();
    let release = ReleaseStamp::from_revision(&repo, "HEAD").unwrap();
    let sha256 = sha256_file(&bin.join("pg-spawnd")).unwrap();
    let receipt = json!({"schema":2, "build_head":release.head, "rust_tree":release.rust_tree,
        "binaries":{"pg-spawnd":{"sha256":sha256, "release_stamp":release.digest}}});
    let state = home.path().join(".local/state/plangraph");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("release-built-tree.json"), receipt.to_string()).unwrap();
    home
}

#[test]
fn an_installed_program_older_than_main_warns() {
    let home = installed();
    let current = observe(home.path()).unwrap();
    assert!(
        current.signals.is_empty() && current.complete,
        "{:?}",
        current.blind
    );

    publish(&home.path().join("code/plangraph"), "two");
    let behind = observe(home.path()).unwrap();
    assert_eq!(behind.signals.len(), 1);
    assert_eq!(behind.signals[0].subject, "older-than-main");
}

#[test]
fn an_old_binary_in_place_of_the_released_one_warns() {
    let home = installed();
    std::fs::write(home.path().join(".local/bin/pg-spawnd"), "an old program").unwrap();
    let seen = observe(home.path()).unwrap();
    assert_eq!(seen.signals.len(), 1);
    assert_eq!(seen.signals[0].subject, "pg-spawnd");

    // Without a receipt nothing proves the source of the installed program.
    std::fs::remove_file(
        home.path()
            .join(".local/state/plangraph/release-built-tree.json"),
    )
    .unwrap();
    let unknown = observe(home.path()).err().unwrap();
    assert!(unknown.contains("no release receipt"), "{unknown}");
}
