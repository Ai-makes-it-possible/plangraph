use super::*;
use std::os::unix::fs::PermissionsExt;

/// Use the shipped hook entry with the sandbox executable destination.
fn message_route() -> (Fixture, Value) {
    let source: Value =
        serde_json::from_str(include_str!("../../../../.claude/settings.json")).unwrap();
    let mut group = source["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["matcher"] == "SendMessage")
        .unwrap()
        .clone();
    let command = group["hooks"][0]["command"].as_str().unwrap();
    group["hooks"][0]["command"] =
        json!(command.replace(".local/share/plangraph/hooks/pg-hook", PATH));
    let fixture = candidate_with_settings(
        "fixture-bin",
        json!({"hooks": {"PreToolUse": [group.clone()]}}),
    );
    (fixture, group)
}

/// Read back both halves of the installed hook and preserve the rest of the user's settings.
#[test]
fn release_installs_message_route_once_and_reports_drift() {
    let (fixture, group) = message_route();
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    let settings = fixture.home.join(".claude/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let unrelated = json!({"type": "command", "command": "other-hook"});
    let original = json!({"theme": "dark", "hooks": {"PreToolUse": [
        {"matcher": "SendMessage", "hooks": [unrelated.clone()]}
    ]}});
    fs::write(&settings, original.to_string()).unwrap();
    fs::set_permissions(&settings, fs::Permissions::from_mode(0o640)).unwrap();
    let repo = fixture.repo.to_str().unwrap();
    let install = || fixture.command(&["host-sync", "--install-release", repo]);
    let check = || fixture.command(&["host-sync", "--check-release", repo, &fixture.tip]);

    for _ in 0..2 {
        let output = install();
        assert!(output.status.success(), "{output:?}");
    }
    let installed = fs::read(&settings).unwrap();
    assert_eq!(
        fs::metadata(&settings).unwrap().permissions().mode() & 0o777,
        0o640
    );
    let doc: Value = serde_json::from_slice(&installed).unwrap();
    assert_eq!(doc["theme"], "dark");
    assert_eq!(
        doc["hooks"]["PreToolUse"],
        json!([{"matcher":"SendMessage", "hooks":[unrelated, group["hooks"][0]]}])
    );
    let output = check();
    assert!(output.status.success(), "{output:?}");

    fs::write(&settings, original.to_string()).unwrap();
    let output = check();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("missing Claude message-route registration"));

    fs::write(&settings, &installed).unwrap();
    fs::remove_file(fixture.home.join(PATH)).unwrap();
    let output = check();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing Claude hook executable"));

    for invalid in [
        "{".to_owned(),
        serde_json::to_string(&json!({"hooks":{"PreToolUse":[{
            "matcher": "SendMessage",
            "hooks": [{"type":"command", "command":group["hooks"][0]["command"], "onFailure":"allow"}]
        }]}})).unwrap(),
    ] {
        fs::write(&settings, &invalid).unwrap();
        let output = install();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(fs::read_to_string(&settings).unwrap(), invalid);
        assert!(!fixture.home.join(PATH).exists());
    }
}

/// A failed release restores settings and executable even if the settings file was new.
#[test]
fn rollout_restores_message_route_user_settings() {
    for prior in [None, Some("{ \"theme\": \"dark\" }\n")] {
        let (fixture, group) = message_route();
        fixture.checks(Some("success"));
        let settings = fixture.home.join(".claude/settings.json");
        if let Some(prior) = prior {
            fs::create_dir_all(settings.parent().unwrap()).unwrap();
            fs::write(&settings, prior).unwrap();
        }
        let bin = fixture.home.join(PATH);
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        let previous = "#!/bin/sh\n# previous hook\nexit 0\n";
        write_executable(&bin, previous);
        write_executable(
            fixture.tools.join("fixture-spawn"),
            format!(
                r#"#!/bin/sh
test -x "$HOME/{PATH}" || exit 11
case "$(cat "$HOME/{PATH}")" in *'# candidate'*) ;; *) exit 12;; esac
cat "$HOME/.claude/settings.json" > "$HOME/observed-settings" || exit 13
exit 14
"#
            ),
        );
        let output = fixture.run();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("dry-run-spawn"),
            "{output:?}"
        );
        let observed: Value =
            serde_json::from_slice(&fs::read(fixture.home.join("observed-settings")).unwrap())
                .unwrap();
        assert_eq!(observed["hooks"]["PreToolUse"], json!([group]));
        assert_eq!(fs::read_to_string(settings).ok().as_deref(), prior);
        assert_eq!(fs::read_to_string(bin).unwrap(), previous);
    }
}
