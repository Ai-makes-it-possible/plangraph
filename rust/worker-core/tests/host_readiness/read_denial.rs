//! Exercise the installed readiness entry point with a disposable Codex stand-in.
use pg_worker_core::executable_test_support::write_private_executable;
use std::{fs, os::unix::fs::symlink, process::Command};

/// The plain-text credential probe must not silently accept --json.
#[test]
fn credential_probe_explicitly_refuses_json() {
    let output = Command::new(env!("CARGO_BIN_EXE_pg-host-readiness"))
        .env_clear()
        .args(["--credential-probe", "--json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--json"));
}

/// The real child must see the control and lose access to the private stand-in.
#[test]
fn credential_probe_checks_configured_rules_and_both_reads() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let config = root.join(".config/plangraph");
    let boundary = root.join("plangraph-denial-probe");
    let codex_home = root.join("resolved-codex");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir(&codex_home).unwrap();
    fs::create_dir(&boundary).unwrap();
    symlink(&codex_home, root.join("codex-link")).unwrap();
    fs::write(
        config.join("site.toml"),
        "[keeper.profiles.reader]\ntoken_file = '~/reader-stand-in'\n[sandbox]\nadditional_read_bans = ['~/plangraph-denial-probe']\n",
    )
    .unwrap();
    let codex = root.join("fake-codex");
    write_private_executable(
        &codex,
        r#"#!/bin/sh
set -eu
HOME=${HOME:-$USERPROFILE}
[ "$1" = sandbox ]
[ "$3" = 'default_permissions="writer"' ]
for path in "$HOME/.config/plangraph/reader.json" "$HOME/selected-reader" "$HOME/reader-stand-in" "$HOME/codex-link/auth.json" "$HOME/resolved-codex/auth.json" "$HOME/plangraph-denial-probe"; do
    printf '%s\n' "$7" | grep -F -- "$path\"=\"none\"" >/dev/null
done
if printf '%s\n' "$7" | grep -F -- "$HOME/plangraph-denial-probe/marker" >/dev/null; then exit 4; fi
for path in "$HOME/.ssh" "$HOME/.git-credentials" "$HOME/.netrc" "$HOME/.config/gh" "$SSH_AUTH_SOCK" "$OG_MEMORY_TOKEN_FILE"; do
    if printf '%s\n' "$7" | grep -F -- "$path\"=\"none\"" >/dev/null; then exit 3; fi
done
shift 7
shift 3
[ "$2" = --child-read-denial ]
[ "$4" = "$HOME/plangraph-denial-probe/marker" ]
case "$3" in "$HOME/plangraph-denial-probe/"*) exit 5 ;; esac
case "$BEHAVIOR" in
    ineffective) exec "$@" ;;
    unreadable-control) mv "$3" "$3.hidden" ;;
esac
mv "$4" "$4.hidden"
rc=0
"$@" || rc=$?
case "$BEHAVIOR" in
    removed) rm "$4.hidden" ;;
    replaced) cp "$4.hidden" "$4"; rm "$4.hidden" ;;
    *) mv "$4.hidden" "$4" ;;
esac
exit "$rc"
"#,
    );
    for (enabled, account_var, behavior, succeeds) in [
        (true, "HOME", "denied", true),
        (true, "USERPROFILE", "denied", true),
        (true, "HOME", "ineffective", false),
        (true, "HOME", "unreadable-control", false),
        (true, "HOME", "removed", false),
        (true, "HOME", "replaced", false),
        (true, "HOME", "missing", false),
        (true, "HOME", "dangling", false),
        (false, "HOME", "denied", false),
    ] {
        let marker = boundary.join("marker");
        if behavior == "missing" {
            fs::remove_file(&marker).unwrap();
        } else {
            fs::write(&marker, b"plangraph disposable read-denial marker\n").unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-host-readiness"));
        command
            .env_clear()
            .env(account_var, root)
            .env("PATH", "/usr/bin:/bin")
            .env("CODEX_HOME", "codex-link")
            .env("PG_CONFIG", "selected-reader")
            .env("SSH_AUTH_SOCK", root.join("agent-stand-in"))
            .env("OG_MEMORY_TOKEN_FILE", root.join("memory-stand-in"))
            .env("BEHAVIOR", behavior)
            .args(["--credential-probe", "--codex"])
            .arg(&codex)
            .args(["--scratch-root"])
            .arg(root)
            .current_dir(root);
        if enabled {
            command.env("PLANGRAPH_NATIVE_WRITER_READ_DENIAL", "1");
        }
        if behavior == "dangling" {
            symlink(root.join("missing-target"), root.join("dangling-link")).unwrap();
            command.env("PG_TOKEN_FILE", root.join("dangling-link"));
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.success(), succeeds, "{behavior}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .contains("CONFIG-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED"),
            succeeds,
        );
        let reason = match behavior {
            "dangling" => "unresolved credential denial path",
            "removed" | "replaced" => "marker was removed, unreadable or replaced",
            "ineffective" => "did not refuse",
            _ => continue,
        };
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
    }
}
