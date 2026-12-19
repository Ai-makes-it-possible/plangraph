use super::*;

/// Recreate an interruption between the timer's receipt publication and journal cleanup.
fn interrupted_rollout() -> Fixture {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    write_executable(
        fixture.tools.join("systemctl"),
        r#"#!/bin/sh
set -eu
state="$HOME/.local/state/plangraph"
if [ -f "$state/rollout-restore.json" ]; then
  /usr/bin/cp "$state/rollout-restore.json" "$HOME"
  /usr/bin/cp -R "$state/rollout-restore.files" "$HOME"
fi
"#,
    );
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let state = fixture.home.join(".local/state/plangraph");
    for name in ["rollout-restore.json", "rollout-restore.files"] {
        fs::rename(fixture.home.join(name), state.join(name)).unwrap();
    }
    fs::remove_file(fixture.tools.join("git")).unwrap();
    write_executable(
        fixture.tools.join("git"),
        "#!/bin/sh\nif [ \"$1\" = fetch ]; then echo 'fixture fetch failure' >&2; exit 1; fi\nexec /usr/bin/git \"$@\"\n",
    );
    fixture
}

/// Stop manual refresh at the fetch so the assertions observe only journal recovery.
fn refresh_until_fetch_fails(fixture: &Fixture) {
    let output = fixture.command(&[
        "host-sync",
        "--refresh-main",
        fixture.repo.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("fixture fetch failure"),
        "{output:?}"
    );
    let state = fixture.home.join(".local/state/plangraph");
    assert!(!state.join("rollout-restore.json").exists());
    assert!(!state.join("rollout-restore.files").exists());
}

/// Find the shared good receipt written by the fixture's timer policy.
fn receipt(fixture: &Fixture) -> PathBuf {
    fixture
        .shared
        .join("example~fixture")
        .join(format!("{}.first.good", fixture.tip))
}

/// A published rollout survives manual recovery even though the following fetch fails.
#[test]
fn refresh_preserves_a_rollout_with_a_published_receipt() {
    let fixture = interrupted_rollout();
    let installed = fixture.home.join(".local/bin/fixture-bin");
    let contents = fs::read(&installed).unwrap();
    refresh_until_fetch_fails(&fixture);
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.tip
    );
    assert_eq!(fs::read(installed).unwrap(), contents);
    assert_eq!(fs::read_to_string(receipt(&fixture)).unwrap(), fixture.tip);
}

/// Journals from older timers can resolve the receipt through the local policy.
#[test]
fn refresh_preserves_a_published_legacy_rollout() {
    let fixture = interrupted_rollout();
    let journal = fixture
        .home
        .join(".local/state/plangraph/rollout-restore.json");
    let mut record: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("completion");
    fs::write(journal, record.to_string()).unwrap();
    let policy = fixture.home.join(".config/plangraph/host-sync.json");
    fs::create_dir_all(policy.parent().unwrap()).unwrap();
    fs::copy(&fixture.config, policy).unwrap();
    refresh_until_fetch_fails(&fixture);
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.tip
    );
}

/// An absent or mismatched receipt leaves the previous release to restore.
#[test]
fn refresh_restores_a_rollout_without_a_matching_receipt() {
    for mismatched in [false, true] {
        let fixture = interrupted_rollout();
        if mismatched {
            fs::write(receipt(&fixture), &fixture.base).unwrap();
        } else {
            fs::remove_file(receipt(&fixture)).unwrap();
        }
        refresh_until_fetch_fails(&fixture);
        assert_eq!(
            Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
            fixture.base
        );
        assert!(!fixture.home.join(".local/bin/fixture-bin").exists());
    }
}
