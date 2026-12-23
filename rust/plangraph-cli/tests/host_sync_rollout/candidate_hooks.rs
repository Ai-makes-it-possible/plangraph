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

#[test]
fn candidate_without_a_needed_hook_is_refused_before_any_change() {
    let fixture = candidate();
    // A controller that cannot read a newer candidate's hooks stages none of them.
    fs::write(fixture.home.join("unreadable-hooks"), "").unwrap();
    fs::remove_file(fixture.tools.join("git")).unwrap();
    write_executable(
        fixture.tools.join("git"),
        r#"#!/bin/sh
case "$*" in
  'show '*':.claude/settings.json')
    if [ -e "$HOME/unreadable-hooks" ]; then
      mv "$HOME/unreadable-hooks" "$HOME/hooks-were-unreadable"
      exit 1
    fi
    ;;
esac
exec /usr/bin/git "$@"
"#,
    );
    let output = fixture.run();
    assert!(fixture.home.join("hooks-were-unreadable").exists());
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("lacks the Claude hook program fixture-hook"),
        "{error}"
    );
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
