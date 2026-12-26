//! A candidate install compiles everything before the rollout snapshot.
use super::super::*;

const HOOK: &str = "#!/bin/sh\n# candidate hook\nexit 0\n";

/// A candidate release whose hook program no release mark names, with every cargo call recorded
/// together with whether the rollout had already taken its snapshot.
fn candidate() -> Fixture {
    let mut fixture = Fixture::new();
    super::super::timer_canary::candidate_cli_with_hook(&mut fixture, "fixture-hook");
    let cargo = fixture.tools.join("cargo");
    fs::rename(&cargo, fixture.tools.join("base-cargo")).unwrap();
    write_executable(
        cargo,
        r#"#!/bin/sh
set -eu
phase=before
[ ! -e "$HOME/.local/state/plangraph/rollout-restore.json" ] || phase=after
printf '%s %s\n' "$phase" "$*" >> "$HOME/cargo-calls"
case " $* " in
  *' --bin fixture-hook '*)
    mkdir -p "$CARGO_TARGET_DIR/release"
    printf '#!/bin/sh\n# candidate hook\nexit 0\n' > "$CARGO_TARGET_DIR/release/fixture-hook"
    chmod 755 "$CARGO_TARGET_DIR/release/fixture-hook"
    ;;
esac
if [ "$1" = metadata ] && [ -e "$HOME/metadata.json" ] && [ ! -e "$HOME/mark-hidden" ]; then
  exec cat "$HOME/metadata.json"
fi
exec "$HOME/../tools/base-cargo" "$@"
"#,
    );
    fixture
}

/// Read the recorded calls, requiring each to precede the snapshot, and return the builds.
fn builds_before_snapshot(fixture: &Fixture) -> Vec<String> {
    let calls = fs::read_to_string(fixture.home.join("cargo-calls")).unwrap();
    assert!(
        calls.lines().all(|call| call.starts_with("before ")),
        "{calls}"
    );
    calls
        .lines()
        .filter(|call| call.starts_with("before build "))
        .map(str::to_owned)
        .collect()
}

#[test]
fn candidate_install_compiles_once_and_only_before_the_snapshot() {
    let fixture = candidate();
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let builds = builds_before_snapshot(&fixture);
    assert_eq!(builds.len(), 1, "{builds:?}");
    assert!(builds[0].contains("--bin fixture-hook"), "{builds:?}");
    assert!(builds[0].contains("--bin plangraph"), "{builds:?}");
    assert_eq!(
        fs::read_to_string(fixture.home.join(super::PATH)).unwrap(),
        HOOK
    );
}

/// Replace the fixture's git link with a shim that runs `script` before the real git.
fn shim_git(fixture: &Fixture, script: &str) {
    fs::remove_file(fixture.tools.join("git")).unwrap();
    write_executable(
        fixture.tools.join("git"),
        format!("#!/bin/sh\n{script}\nexec /usr/bin/git \"$@\"\n"),
    );
}

const UNREADABLE_HOOKS: &str = r#"case "$*" in
  'show '*':.claude/settings.json')
    if [ -e "$HOME/unreadable-hooks" ]; then
      mv "$HOME/unreadable-hooks" "$HOME/hooks-were-unreadable"
      exit 1
    fi
    ;;
esac"#;

/// A controller that cannot read a newer candidate's hooks stages none of them.
fn unreadable_hooks(fixture: &Fixture) {
    fs::write(fixture.home.join("unreadable-hooks"), "").unwrap();
    shim_git(fixture, UNREADABLE_HOOKS);
}

/// Commit a crate at `rust/<dir>` that marks the hook's binary name, in a release whose workspace
/// lists `members` and whose CLI crate marks `cli_marks`.
fn mark_the_hook_name_in(fixture: &mut Fixture, dir: &str, members: &str, cli_marks: &str) {
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.tip]);
    fs::create_dir_all(fixture.repo.join("rust").join(dir)).unwrap();
    for (path, text) in [
        (
            "Cargo.toml".to_owned(),
            format!("[workspace]\nmembers = [{members}]\n"),
        ),
        (
            "plangraph-cli/Cargo.toml".to_owned(),
            format!("[package]\nname = \"plangraph-cli\"\n[package.metadata.plangraph]\nhost-binaries = [{cli_marks}]\n"),
        ),
        (
            format!("{dir}/Cargo.toml"),
            "[package]\nname = \"other\"\n[package.metadata.plangraph]\nhost-binaries = [\"fixture-hook\"]\n".to_owned(),
        ),
    ] {
        fs::write(fixture.repo.join("rust").join(path), text).unwrap();
    }
    Fixture::git_at(&fixture.repo, &["add", "rust"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "second mark of the hook name",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(&fixture.repo, &["push", "-q", "origin", "main"]);
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    fixture.checks(Some("success"));
}

/// Two release members that mark and build the hook's binary, the second at `rust/<dir>`, on a
/// consumer of a build host whose producer saw only the first.
fn shared_hook_name(dir: &str, members: &str) -> Fixture {
    let mut fixture = candidate();
    mark_the_hook_name_in(
        &mut fixture,
        dir,
        members,
        r#""plangraph", "pg-spawnd", "fixture-hook""#,
    );
    let package = |name: &str, bins: &[&str]| {
        let targets: Vec<_> = bins
            .iter()
            .map(|bin| json!({"name": bin, "kind": ["bin"]}))
            .collect();
        json!({"name": name, "targets": targets, "metadata": {"plangraph": {"host-binaries": bins}}})
    };
    fs::write(
        fixture.home.join("metadata.json"),
        json!({"packages": [
            package("plangraph-cli", &["plangraph", "pg-spawnd", "fixture-hook"]),
            package("other", &["fixture-hook"]),
        ]})
        .to_string(),
    )
    .unwrap();
    let hidden = format!(
        r#"case "$*" in
  'show '*':rust/{dir}/Cargo.toml')
    [ ! -e "$HOME/mark-hidden" ] || {{ printf '[package]\nname = "other"\n'; exit 0; }} ;;
esac"#
    );
    shim_git(&fixture, &format!("{UNREADABLE_HOOKS}\n{hidden}"));
    fs::write(fixture.home.join("mark-hidden"), "").unwrap();
    super::use_build_host(&fixture);
    fs::remove_file(fixture.home.join("mark-hidden")).unwrap();
    fixture
}

/// Require a failed cycle that left the checkout and the host files alone, and return its errors.
fn refused_before_any_change(fixture: &Fixture, output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.base
    );
    for path in [
        super::PATH,
        ".local/bin/plangraph",
        ".local/state/plangraph/rollout-restore.json",
    ] {
        assert!(!fixture.home.join(path).exists(), "{path}");
    }
    assert!(!fixture.home.join("requests").exists());
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const SHARED_NAME: &str = "binary fixture-hook is built by package other and package plangraph-cli";

/// The build host's receipt names the hook's binary; the stage sees that two members build it.
fn refused_by_the_stage(fixture: &Fixture) {
    let output = fixture.run();
    let error = refused_before_any_change(fixture, &output);
    assert!(error.contains(SHARED_NAME), "{error}");
    assert!(!error.contains("candidate release v1 refused"), "{error}");
}

#[test]
fn producer_binary_of_another_package_is_refused_by_the_stage() {
    refused_by_the_stage(&shared_hook_name("other", r#""plangraph-cli", "other""#));
}

#[test]
fn a_nested_release_member_mark_counts() {
    refused_by_the_stage(&shared_hook_name(
        "tools/other",
        r#""plangraph-cli", "tools/other""#,
    ));
}

#[test]
fn a_member_pattern_stops_the_release_before_any_change() {
    let mut fixture = candidate();
    mark_the_hook_name_in(
        &mut fixture,
        "tools/other",
        r#""plangraph-cli", "tools/*""#,
        r#""plangraph", "pg-spawnd""#,
    );
    let output = fixture.run();
    let error = refused_before_any_change(&fixture, &output);
    assert!(
        error.contains("workspace member pattern tools/* is not supported, write the folder name"),
        "{error}"
    );
}

#[test]
fn a_crate_outside_the_release_workspace_does_not_block() {
    let mut fixture = candidate();
    mark_the_hook_name_in(
        &mut fixture,
        "other",
        r#""plangraph-cli""#,
        r#""plangraph", "pg-spawnd""#,
    );
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        fs::read_to_string(fixture.home.join(super::PATH)).unwrap(),
        HOOK
    );
}

#[test]
fn candidate_refuses_a_shared_hook_name_the_controller_did_not_see() {
    let fixture = shared_hook_name("other", r#""plangraph-cli", "other""#);
    fs::write(fixture.home.join("unreadable-hooks"), "").unwrap();
    let output = fixture.run();
    let error = refused_before_any_change(&fixture, &output);
    assert!(error.contains(SHARED_NAME), "{error}");
    assert!(
        error.contains("prepare candidate release: candidate release v1 refused"),
        "{error}"
    );
}

#[test]
fn candidate_without_a_needed_hook_is_refused_before_any_change() {
    let fixture = candidate();
    unreadable_hooks(&fixture);
    let output = fixture.run();
    assert!(fixture.home.join("hooks-were-unreadable").exists());
    let error = refused_before_any_change(&fixture, &output);
    // Only the stage wraps a refusal this way; activation would report its own step.
    assert!(
        error.contains("prepare candidate release: candidate release v1 refused"),
        "{error}"
    );
    assert!(
        error.contains("lacks the Claude hook program fixture-hook"),
        "{error}"
    );
    builds_before_snapshot(&fixture);
}

#[test]
fn producer_receipt_without_a_hook_builds_it_before_the_snapshot() {
    let fixture = candidate();
    super::use_build_host(&fixture);
    let record = fixture
        .temp
        .path()
        .join("build-state/release-built-tree.json");
    let mut receipt: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let removed = receipt["binaries"]
        .as_object_mut()
        .unwrap()
        .remove("fixture-hook");
    assert!(removed.is_some(), "{receipt}");
    fs::write(&record, receipt.to_string()).unwrap();
    fs::remove_file(fixture.home.join("cargo-calls")).unwrap();

    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let builds = builds_before_snapshot(&fixture);
    assert_eq!(builds.len(), 1, "{builds:?}");
    assert!(builds[0].contains("--bin fixture-hook"), "{builds:?}");
    assert!(!builds[0].contains("--bin plangraph"), "{builds:?}");
    assert_eq!(
        fs::read_to_string(fixture.home.join(super::PATH)).unwrap(),
        HOOK
    );
}
