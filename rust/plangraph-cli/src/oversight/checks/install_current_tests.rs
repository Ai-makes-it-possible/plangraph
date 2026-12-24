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
    installed_with("")
}

fn installed_with(manifest: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let repo = home.path().join("code/plangraph");
    std::fs::create_dir_all(repo.join("rust")).unwrap();
    std::fs::create_dir_all(repo.join("deploy")).unwrap();
    std::fs::write(repo.join("deploy/manifest.toml"), manifest).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    // The checkout is its own remote, so publishing moves the main that the check asks for.
    git(&repo, &["remote", "add", "origin", "."]);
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

#[test]
fn a_change_of_the_deploy_inputs_alone_warns() {
    let home = installed();
    let repo = home.path().join("code/plangraph");
    std::fs::write(repo.join("deploy/manifest.toml"), "# changed\n").unwrap();
    git(&repo, &["commit", "-qam", "inputs"]);
    let seen = observe(home.path()).unwrap();
    assert_eq!(seen.signals.len(), 1);
    assert_eq!(seen.signals[0].subject, "older-than-main");
}

#[test]
fn a_main_that_the_remote_cannot_confirm_is_not_current() {
    let home = installed();
    let repo = home.path().join("code/plangraph");
    git(&repo, &["remote", "set-url", "origin", "gone"]);
    let unknown = observe(home.path()).err().unwrap();
    assert!(
        unknown.contains("main of the remote unreadable"),
        "{unknown}"
    );
}

/// A main that the checkout never fetched is named by fixed words, without git's own output.
#[test]
fn a_remote_main_that_the_checkout_lacks_is_named_without_git_output() {
    let home = installed();
    let repo = home.path().join("code/plangraph");
    git(home.path(), &["clone", "-q", "code/plangraph", "remote"]);
    publish(&home.path().join("remote"), "two");
    git(&repo, &["remote", "set-url", "origin", "../../remote"]);
    let unknown = observe(home.path()).err().unwrap();
    assert_eq!(unknown, "main of the remote is not in the checkout");
}

#[test]
fn an_old_program_at_a_second_install_path_warns() {
    let home = installed_with(
        "[[binary]]\npackage = \"pg-spawnd\"\nbin = \"pg-spawnd\"\nhosts = [\"all\"]\n\
         install_paths = [{ path = \"~/system/pg-spawnd\", hosts = [\"all\"] }]\n\
         first_run = \"pg-spawnd --version prints\"\n",
    );
    assert!(observe(home.path()).unwrap().signals.is_empty());
    std::fs::create_dir(home.path().join("system")).unwrap();
    let second = home.path().join("system/pg-spawnd");
    std::fs::write(&second, "an old program").unwrap();
    let seen = observe(home.path()).unwrap();
    assert_eq!(seen.signals.len(), 1);
    assert_eq!(seen.signals[0].subject, second.display().to_string());
}

#[test]
fn the_receipt_written_last_speaks_for_the_shared_directory() {
    let home = installed();
    let state = home.path().join(".local/state/plangraph");
    let current = std::fs::read_to_string(state.join("release-built-tree.json")).unwrap();
    let keeper = crate::host_sync::release::stamp_path(&state, true).with_extension("json");
    let stale = current.replace(
        &sha256_file(&home.path().join(".local/bin/pg-spawnd")).unwrap(),
        &"0".repeat(64),
    );
    std::fs::write(&keeper, stale).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let file = std::fs::File::options().write(true).open(&keeper).unwrap();
    file.set_modified(old).unwrap();
    assert!(observe(home.path()).unwrap().signals.is_empty());
}

#[test]
fn a_program_that_only_the_older_receipt_lists_is_still_checked() {
    let home = installed();
    let state = home.path().join(".local/state/plangraph");
    let current = std::fs::read_to_string(state.join("release-built-tree.json")).unwrap();
    let mut other: Value = serde_json::from_str(&current).unwrap();
    let backup = other["binaries"]["pg-spawnd"].clone();
    other["binaries"] = json!({"pg-keeper-backup": backup});
    other["build_head"] = json!("older-build");
    let keeper = crate::host_sync::release::stamp_path(&state, true).with_extension("json");
    std::fs::write(&keeper, other.to_string()).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let file = std::fs::File::options().write(true).open(&keeper).unwrap();
    file.set_modified(old).unwrap();
    // A host that no longer has the program owes nothing for it.
    assert!(observe(home.path()).unwrap().complete);
    std::fs::write(
        home.path().join(".local/bin/pg-keeper-backup"),
        "an old one",
    )
    .unwrap();
    let seen = observe(home.path()).unwrap();
    assert_eq!(seen.signals.len(), 1);
    assert_eq!(seen.signals[0].subject, "pg-keeper-backup");
    assert_eq!(seen.signals[0].evidence["released_head"], "older-build");
}

/// The warning names the build of the stale program, not the current head of the newer receipt.
#[test]
fn a_stale_program_of_the_older_receipt_is_warned_with_its_build_head() {
    let home = installed();
    let state = home.path().join(".local/state/plangraph");
    let current = state.join("release-built-tree.json");
    let stale: Value = serde_json::from_str(&std::fs::read_to_string(&current).unwrap()).unwrap();

    let repo = home.path().join("code/plangraph");
    publish(&repo, "two");
    let two = ReleaseStamp::from_revision(&repo, "HEAD").unwrap();
    let mut newer = stale.clone();
    newer["build_head"] = json!(two.head);
    newer["rust_tree"] = json!(two.rust_tree);
    newer["binaries"]["pg-spawnd"]["release_stamp"] = json!(two.digest);
    std::fs::write(&current, newer.to_string()).unwrap();

    let mut older = stale.clone();
    older["binaries"] = json!({"pg-keeper-backup": stale["binaries"]["pg-spawnd"]});
    older["build_head"] = json!("older-build");
    let keeper = crate::host_sync::release::stamp_path(&state, true).with_extension("json");
    std::fs::write(&keeper, older.to_string()).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let file = std::fs::File::options().write(true).open(&keeper).unwrap();
    file.set_modified(old).unwrap();
    std::fs::write(
        home.path().join(".local/bin/pg-keeper-backup"),
        "program one",
    )
    .unwrap();

    let seen = observe(home.path()).unwrap();
    assert_eq!(seen.signals.len(), 1, "{:?}", seen.signals);
    assert_eq!(seen.signals[0].subject, "older-than-main");
    assert_eq!(seen.signals[0].evidence["installed_head"], "older-build");
}

#[test]
fn an_unreadable_older_receipt_does_not_hide_a_replaced_program() {
    let home = installed();
    let state = home.path().join(".local/state/plangraph");
    let keeper = crate::host_sync::release::stamp_path(&state, true).with_extension("json");
    std::fs::write(&keeper, "torn").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let file = std::fs::File::options().write(true).open(&keeper).unwrap();
    file.set_modified(old).unwrap();
    std::fs::write(home.path().join(".local/bin/pg-spawnd"), "an old program").unwrap();
    let seen = observe(home.path()).unwrap();
    assert_eq!(seen.signals.len(), 1);
    assert_eq!(seen.signals[0].subject, "pg-spawnd");
    assert!(!seen.complete);
    assert!(seen.blind.unwrap().contains("release receipt unreadable"));
}

/// Main moves and is installed between the answer of the remote and the read of the receipt.
#[test]
fn an_install_that_ends_while_the_remote_is_asked_raises_no_warning() {
    let home = installed();
    let repo = home.path().join("code/plangraph");
    publish(&repo, "two");
    let two = ReleaseStamp::from_revision(&repo, "HEAD").unwrap();
    git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
    let receipt = home
        .path()
        .join(".local/state/plangraph/release-built-tree.json");
    let mut next: Value =
        serde_json::from_str(&std::fs::read_to_string(&receipt).unwrap()).unwrap();
    next["build_head"] = json!(two.head);
    next["rust_tree"] = json!(two.rust_tree);
    next["binaries"]["pg-spawnd"]["release_stamp"] = json!(two.digest);
    let prepared = home.path().join("next-receipt");
    std::fs::write(&prepared, next.to_string()).unwrap();
    let script = home.path().join("upload-pack");
    let marker = home.path().join("installed-once");
    std::fs::write(
        &script,
        format!(
            "git-upload-pack \"$@\"\n[ -e '{marker}' ] && exit 0\ntouch '{marker}'\n\
             git --git-dir='{git_dir}' update-ref refs/heads/main {head}\n\
             cp '{prepared}' '{receipt}'\n",
            marker = marker.display(),
            git_dir = repo.join(".git").display(),
            head = two.head,
            prepared = prepared.display(),
            receipt = receipt.display(),
        ),
    )
    .unwrap();
    let pack = format!("sh '{}'", script.display());
    git(&repo, &["config", "remote.origin.uploadpack", &pack]);
    let seen = observe(home.path()).unwrap();
    assert!(marker.exists());
    assert!(seen.signals.is_empty(), "{}", seen.signals[0].summary);
    assert!(seen.complete, "{:?}", seen.blind);
}

/// A release install takes the lock without waiting, so none may be held during the request.
#[test]
fn the_remote_is_asked_while_no_install_lock_is_held() {
    let home = installed();
    let lock = home
        .path()
        .join(".local/state/plangraph/release-install.lock");
    std::fs::write(&lock, "").unwrap();
    let probe = format!("flock -n -x '{}' git-upload-pack", lock.display());
    let repo = home.path().join("code/plangraph");
    git(&repo, &["config", "remote.origin.uploadpack", &probe]);
    let seen = observe(home.path()).unwrap();
    assert!(seen.signals.is_empty() && seen.complete, "{:?}", seen.blind);
}
