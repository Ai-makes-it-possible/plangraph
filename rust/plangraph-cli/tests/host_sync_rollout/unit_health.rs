use super::*;

/// The live rollout keeps a release after a fresh successful oneshot completion.
#[test]
fn transient_unit_failure_keeps_candidate_release() {
    for retained in ["inactive", "active"] {
        let fixture = first_cycle::known_good_fixture();
        fixture.checks(Some("success"));
        fs::write(fixture.home.join("complete-rerun"), []).unwrap();
        mock_oneshot(&fixture, retained);
        let output = fixture.run();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("WARN host-sync unit recovered: wake.service"),
            "{output:?}"
        );
        assert_eq!(
            Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
            fixture.tip
        );
        assert!(super::false_alarm::marker(&fixture, "first.good").is_file());
        assert!(!super::false_alarm::marker(&fixture, "pending").exists());
        assert!(!super::false_alarm::marker(&fixture, "bad").exists());
        assert!(super::review::open_findings(&fixture)
            .iter()
            .any(|finding| finding["evidence"]["unit"] == "wake.service"));
        let next = fixture.run();
        assert!(next.status.success(), "{next:?}");
        assert!(super::review::open_findings(&fixture).is_empty());
        assert_eq!(
            fs::read_to_string(fixture.home.join("reruns")).unwrap(),
            "wake.service\n"
        );
    }
}

/// Keep a release after an incomplete rerun and clear its finding with read-only evidence.
#[test]
fn indeterminate_unit_is_reprobed_on_next_live_sync() {
    let fixture = first_cycle::known_good_fixture();
    fixture.checks(Some("success"));
    mock_oneshot(&fixture, "inactive");
    let first = fixture.run();
    assert!(first.status.success(), "{first:?}");
    assert!(
        String::from_utf8_lossy(&first.stderr).contains("NOT VERIFIED wake.service"),
        "{first:?}"
    );
    assert!(super::false_alarm::marker(&fixture, "first.good").is_file());
    assert!(!super::false_alarm::marker(&fixture, "pending").exists());
    let open = serde_json::to_string(&super::review::open_findings(&fixture)).unwrap();
    assert!(open.contains("NOT VERIFIED wake.service"), "{open}");
    fs::write(fixture.home.join("complete-rerun"), []).unwrap();
    let repeat = fixture.run();
    assert!(repeat.status.success(), "{repeat:?}");
    assert!(super::review::open_findings(&fixture).is_empty());
    assert_rerun(&fixture, Some("wake.service"));
}

/// Persist a verified post-activation failure while the inbox is contended, even after main advances.
#[test]
fn failed_reprobe_is_delivered_when_inbox_unlocks() {
    let mut fixture = first_cycle::known_good_fixture();
    fixture.checks(Some("success"));
    mock_oneshot(&fixture, "inactive");
    let first = fixture.run();
    assert!(
        first.status.success()
            && String::from_utf8_lossy(&first.stderr).contains("NOT VERIFIED wake.service"),
        "{first:?}"
    );
    let old_candidate = fixture.tip.clone();
    let inbox = fixture
        .home
        .join(".local/state/plangraph/oversight/inbox.plangraph-lock");
    let lock = fs::OpenOptions::new().write(true).open(inbox).unwrap();
    lock.lock().unwrap();
    fs::write(fixture.home.join("failed-rerun"), []).unwrap();
    let contended = fixture.run();
    assert!(
        contended.status.success()
            && String::from_utf8_lossy(&contended.stderr).contains("contention deadline expired"),
        "{contended:?}"
    );
    let evidence = fixture
        .home
        .join(".local/state/plangraph/rollout-unit-evidence.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&evidence).unwrap()).unwrap();
    assert_eq!(saved["probes"][0]["delivery"], "Failed");
    let mut unresolved = saved["probes"][0].clone();
    unresolved["delivery"] = Value::Null;
    saved["probes"].as_array_mut().unwrap().push(unresolved);
    fs::write(&evidence, serde_json::to_vec(&saved).unwrap()).unwrap();
    drop(lock);
    fs::remove_file(fixture.home.join("failed-rerun")).unwrap();
    super::unit_regressions::release_units(&mut fixture, "# newer candidate", &[]);
    fixture.checks(None);
    let later = fixture.run();
    assert!(later.status.success(), "{later:?}");
    let open = serde_json::to_string(&super::review::open_findings(&fixture)).unwrap();
    assert!(
        open.contains("wake.service failed after release activation")
            && open.contains(&old_candidate),
        "{open}"
    );
    let pending: Value = serde_json::from_slice(&fs::read(&evidence).unwrap()).unwrap();
    assert_eq!(pending["probes"].as_array().unwrap().len(), 1);
    assert!(pending["probes"][0]["delivery"].is_null());
    assert_rerun(&fixture, Some("wake.service"));
    assert!(!fixture
        .shared
        .join("example~fixture")
        .join(format!("{old_candidate}.pending"))
        .exists());
}

/// Model one accepted start and publish its completion only when the fixture allows it.
fn mock_oneshot(fixture: &Fixture, retained: &str) {
    write_executable(
        fixture.tools.join("systemctl"),
        format!(
            r#"#!/bin/sh
set -eu
[ "$#" -ge 3 ] || exit 0
case "$2 $3" in
  "list-units --state=active") printf 'wake.service loaded active running\n' ;;
  "list-units --state=failed")
if [ -x "$HOME/.local/bin/fixture-bin" ] && [ ! -e "$HOME/reruns" ]; then
    printf 'wake.service loaded failed failed\n'
fi ;;
  "--no-block start")
[ "$*" = '--user --no-block start -- wake.service' ]
echo wake.service >> "$HOME/reruns" ;;
  "show --no-pager")
if [ -e "$HOME/reruns" ] && [ -e "$HOME/failed-rerun" ]; then
    printf 'Id=wake.service\nType=oneshot\nActiveState=failed\nResult=exit-code\nInvocationID=22222222222222222222222222222222\n'
elif [ -e "$HOME/reruns" ] && [ -e "$HOME/complete-rerun" ]; then
    printf 'Id=wake.service\nType=oneshot\nActiveState={retained}\nSubState=exited\nResult=success\nInvocationID=22222222222222222222222222222222\n'
else
    printf 'Id=wake.service\nType=oneshot\nActiveState=failed\nResult=exit-code\nInvocationID=11111111111111111111111111111111\n'
fi ;;
esac
"#
        ),
    );
    write_executable(
        fixture.tools.join("journalctl"),
        r#"#!/bin/sh
set -eu
case " $* " in
  *" --since=@"*)
if [ -e "$HOME/reruns" ] && [ -e "$HOME/complete-rerun" ]; then
    now=$(/usr/bin/date +%s%6N)
    printf '{"USER_UNIT":"wake.service","INVOCATION_ID":"22222222222222222222222222222222","__REALTIME_TIMESTAMP":"%s","MESSAGE_ID":"7ad2d189f7e94e70a38c781354912448"}\n' "$now"
fi ;;
esac
"#,
    );
}

/// Give an existing inventory fixture contradictory old state and fresh failed reruns.
pub(super) fn persistent_manager(fixture: &Fixture) {
    let manager = fixture.tools.join("systemctl");
    fs::rename(&manager, fixture.tools.join("systemctl-inventory")).unwrap();
    write_executable(
        &manager,
        r#"#!/bin/sh
case "${2-}" in
  --no-block)
    [ "$3" = start ] && [ "$4" = -- ] || exit 2
    shift 4
    printf '%s\n' "$@" >> "$HOME/reruns"
    exit 0 ;;
  show)
    for unit do :; done
    count=0
    if [ -f "$HOME/reruns" ]; then
        count=$(/usr/bin/grep -xcF -- "$unit" "$HOME/reruns" || :)
    fi
    printf 'Id=%s\nType=oneshot\nActiveState=failed\nSubState=failed\nResult=exit-code\nInvocationID=%032d\n' "$unit" "$((count + 1))"
    exit 0 ;;
esac
exec "${0%/*}/systemctl-inventory" "$@"
"#,
    );
    let journal = fixture.tools.join("journalctl");
    fs::rename(&journal, fixture.tools.join("journalctl-baseline")).unwrap();
    write_executable(
        &journal,
        r#"#!/bin/sh
case " $* " in
  *" --since=@"*) exit 0 ;;
esac
exec "${0%/*}/journalctl-baseline" "$@"
"#,
    );
}

/// Verify exactly one rerun of its selected unit, or no reruns for excluded failures.
pub(super) fn assert_rerun(fixture: &Fixture, expected: Option<&str>) {
    let rows = fs::read_to_string(fixture.home.join("reruns")).unwrap_or_default();
    assert_eq!(
        rows.lines().collect::<Vec<_>>(),
        expected.into_iter().collect::<Vec<_>>()
    );
}
