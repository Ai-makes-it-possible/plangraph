use super::*;
use std::os::unix::fs::PermissionsExt;

/// Use the shipped hook entry with the sandbox executable destination.
fn message_route_group() -> Value {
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
    group
}

/// Build a release that registers the pinned hook in the test home.
fn message_route() -> (Fixture, Value) {
    let group = message_route_group();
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
    let unrelated = json!({"type": "command", "command": "other-hook > message-route.log"});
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

/// Read the candidate's actual journal using the file restore format of the older parent.
#[test]
fn an_older_parent_can_restore_the_candidate_settings_journal() {
    #[derive(serde::Deserialize)]
    struct ParentJournal {
        path: PathBuf,
        repo: PathBuf,
        base: String,
        sha: String,
        files: Vec<ParentFile>,
    }
    #[derive(serde::Deserialize)]
    struct ParentFile {
        target: PathBuf,
        copy: Option<PathBuf>,
        link: Option<PathBuf>,
    }

    for prior in [None, Some("{ \"theme\": \"dark\" }\n")] {
        let mut fixture = Fixture::new();
        super::super::timer_canary::candidate_cli_with_hook(&mut fixture, "plangraph");
        Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
        let group = message_route_group();
        fs::write(
            fixture.repo.join(".claude/settings.json"),
            json!({"hooks":{"PreToolUse":[group]}}).to_string(),
        )
        .unwrap();
        Fixture::git_at(&fixture.repo, &["add", ".claude/settings.json"]);
        Fixture::git_at(
            &fixture.repo,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                "register the candidate route",
            ],
        );
        fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
        Fixture::git_at(&fixture.repo, &["push", "-q", "origin", "main"]);
        Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
        fixture.checks(Some("success"));
        let settings = fixture.home.join(".claude/settings.json");
        if let Some(prior) = prior {
            fs::create_dir_all(settings.parent().unwrap()).unwrap();
            fs::write(&settings, prior).unwrap();
        }
        write_executable(
            fixture.tools.join("fixture-spawn"),
            r#"#!/bin/sh
set -eu
/usr/bin/cp "$HOME/.claude/settings.json" "$HOME/candidate-settings"
/usr/bin/cp "$HOME/.local/state/plangraph/rollout-restore.json" "$HOME/parent-journal"
/usr/bin/cp -R "$HOME/.local/state/plangraph/rollout-restore.files" "$HOME/parent-backups"
exit 14
"#,
        );
        let output = fixture.run();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("dry-run-spawn"),
            "{output:?}"
        );
        let journal: ParentJournal =
            serde_json::from_slice(&fs::read(fixture.home.join("parent-journal")).unwrap())
                .unwrap();
        assert_eq!(
            journal.path,
            fixture
                .home
                .join(".local/state/plangraph/rollout-restore.json")
        );
        assert_eq!(journal.repo, fixture.repo.canonicalize().unwrap());
        assert_eq!(journal.base, fixture.base);
        assert_eq!(journal.sha, fixture.tip);
        let backup = journal
            .files
            .into_iter()
            .find(|file| file.target == settings)
            .expect("the older parent must see the settings in its file list");
        assert!(backup.link.is_none());
        let candidate = fs::read(fixture.home.join("candidate-settings")).unwrap();
        fs::write(&settings, candidate).unwrap();
        if let Some(copy) = backup.copy {
            let saved = fixture
                .home
                .join("parent-backups")
                .join(copy.file_name().unwrap());
            fs::write(&settings, fs::read(saved).unwrap()).unwrap();
        } else {
            fs::remove_file(&settings).unwrap();
        }
        assert_eq!(fs::read_to_string(settings).ok().as_deref(), prior);
    }
}

/// A missing or unreadable installed revision does not prevent adopting the exact route
/// or adding it to settings that have no registration.
#[test]
fn a_release_route_install_only_reads_history_for_a_replacement() {
    let (fixture, group) = message_route();
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    let install = || {
        fixture.command(&[
            "host-sync",
            "--install-release",
            fixture.repo.to_str().unwrap(),
        ])
    };
    let output = install();
    assert!(output.status.success(), "{output:?}");
    let settings = fixture.home.join(".claude/settings.json");
    let receipt = fixture
        .home
        .join(".local/state/plangraph/release-built-tree.json");
    let mut document: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    document["activated_head"] = json!("f".repeat(40));
    fs::write(&receipt, document.to_string()).unwrap();
    let output = install();
    assert!(output.status.success(), "{output:?}");
    fs::write(&receipt, "{").unwrap();
    fs::remove_file(&settings).unwrap();
    let output = install();
    assert!(output.status.success(), "{output:?}");
    let installed: Value = serde_json::from_slice(&fs::read(settings).unwrap()).unwrap();
    assert_eq!(installed["hooks"]["PreToolUse"], json!([group]));
}

/// A manually wrapped route is a conflicting registration and does not get a second hook.
#[test]
fn a_release_refuses_an_existing_wrapped_route() {
    let (fixture, _) = message_route();
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    let settings = fixture.home.join(".claude/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    for wrapper in [
        "bash -c 'exec /somewhere/pg-hook message-route'",
        "env ROUTE_TEST=1 /somewhere/pg-hook message-route",
        "timeout 5 /somewhere/pg-hook message-route",
    ] {
        let original = json!({"hooks":{"PreToolUse":[{"matcher":"SendMessage","hooks":[
            {"type":"command","command":wrapper}
        ]}]}})
        .to_string();
        fs::write(&settings, &original).unwrap();
        let output = fixture.command(&[
            "host-sync",
            "--install-release",
            fixture.repo.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(1), "{wrapper}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("incompatible Claude message-route")
        );
        assert_eq!(fs::read_to_string(&settings).unwrap(), original);
    }
}

/// The release upgrades the documented manual registration through a dotfile link.
#[test]
fn release_migrates_manual_route_in_linked_settings() {
    let (fixture, group) = message_route();
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    let settings = fixture.home.join(".claude/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let target = fixture.home.join("linked-settings.json");
    let mut old = group.clone();
    old["hooks"][0].as_object_mut().unwrap().remove("onFailure");
    fs::write(&target, json!({"hooks": {"PreToolUse": [old]}}).to_string()).unwrap();
    std::os::unix::fs::symlink(&target, &settings).unwrap();
    let output = fixture.command_with(
        &[("CLAUDE_CONFIG_DIR", "other-config")],
        &[
            "host-sync",
            "--install-release",
            fixture.repo.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{output:?}");
    assert!(settings.is_symlink());
    assert!(!fixture.temp.path().join("other-config").exists());
    let installed: Value = serde_json::from_slice(&fs::read(&target).unwrap()).unwrap();
    assert_eq!(installed["hooks"]["PreToolUse"], json!([group]));
}

/// A registered command from the installed release can be upgraded in place.
#[test]
fn release_upgrades_the_installed_message_route() {
    let (fixture, mut group) = message_route();
    let repo = fixture.repo.to_str().unwrap();
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    let install = || fixture.command(&["host-sync", "--install-release", repo]);
    let output = install();
    assert!(output.status.success(), "{output:?}");
    let original = group["hooks"][0]["command"].as_str().unwrap();
    group["hooks"][0]["command"] = json!(original.replace("$HOME/", "${HOME}/"));
    group["hooks"][0]["timeout"] = json!(10);
    fs::write(
        fixture.repo.join(".claude/settings.json"),
        json!({"hooks": {"PreToolUse": [group.clone()]}}).to_string(),
    )
    .unwrap();
    Fixture::git_at(&fixture.repo, &["add", ".claude/settings.json"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "upgrade route command",
        ],
    );
    let output = install();
    assert!(output.status.success(), "{output:?}");
    let settings: Value =
        serde_json::from_slice(&fs::read(fixture.home.join(".claude/settings.json")).unwrap())
            .unwrap();
    assert_eq!(settings["hooks"]["PreToolUse"], json!([group]));
}

/// A failed release removes its registration while preserving changes made during health checks.
#[test]
fn rollout_preserves_concurrent_message_route_settings_edits() {
    let (fixture, group) = message_route();
    fixture.checks(Some("success"));
    let edited = json!({"theme": "changed", "hooks": {"PreToolUse": [group]}});
    write_executable(
        fixture.tools.join("fixture-spawn"),
        format!(
            r#"#!/bin/sh
set -eu
test -s "$HOME/.claude/settings.json"
cat > "$HOME/edited-settings" <<'SETTINGS'
{edited}
SETTINGS
mv "$HOME/edited-settings" "$HOME/.claude/settings.json"
exit 14
"#,
        ),
    );
    let output = fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("dry-run-spawn"));
    let settings: Value =
        serde_json::from_slice(&fs::read(fixture.home.join(".claude/settings.json")).unwrap())
            .unwrap();
    assert_eq!(settings, json!({"theme": "changed"}));
}
