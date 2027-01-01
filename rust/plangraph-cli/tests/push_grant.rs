//! Public rule 3.55 CLI and handoff entry points with no provisioned authority.
#![cfg(unix)]

use std::{fs, process::Command};

/// A caller cannot opt into a grant merely by supplying a ref, item and session.
#[test]
fn push_grant_cli_reports_missing_authority() {
    let home = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .env_clear()
        .env("HOME", home.path())
        .current_dir(home.path())
        .args([
            "push-grant",
            "check",
            "--ref",
            "refs/heads/lane/fixture-cli-unbound",
            "--item",
            "plangraph:FIXTURE-CLI-UNBOUND",
            "--session",
            "fixture-cli-0001",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        matches!(output.status.code(), Some(2 | 3)) && text.contains("rule 3.55"),
        "{output:?}"
    );
    assert!(text.contains("ask routing"), "{output:?}");
}

/// The actual checker rejects unsigned bypass advice in every section, before worklog writes.
#[test]
fn handoff_check_rejects_bypass_instructions_with_card_line_numbers() {
    let home = tempfile::tempdir().unwrap();
    let card = home.path().join("fixture.card.md");
    for (line, payload) in [
        (15, "- push --no-verify"),
        (15, "- push --force-with-lease D-6374"),
        (15, "- git -c core.hooksPath=/dev/null push"),
        (15, "- SKIP_TESTS=1 git push"),
        (15, "- PREFLIGHT_SKIP=1 git push"),
        (15, "- PG_POLICY_SKIP=1 git push"),
        (15, "- push --no-verify D-6374"),
        (13, "  push --no-verify"),
    ] {
        let mut rows = vec![
            "# L1 card · sample-0002 · 2026-12-20T10:00Z",
            "## Goal",
            "- hand off",
            "## Keeper",
            "- none",
            "## Done",
            "- none",
            "## In flight",
            "- none",
            "## Planned",
            "- none",
            "## Open",
            "- none",
            "## Traps",
            "- none",
            "## Drill-down",
            "- none",
        ];
        rows[line - 1] = payload;
        fs::write(&card, rows.join("\n")).unwrap();
        for mode in ["--check-card-json", "--log"] {
            let output = Command::new(env!("CARGO_BIN_EXE_handoff-check"))
                .env_clear()
                .env("HOME", home.path())
                .arg(&card)
                .arg(mode)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout);
            assert_eq!(output.status.code(), Some(1), "{payload}: {output:?}");
            assert!(
                text.contains(&format!("line {line}:")) && text.contains("rule 3.55"),
                "{payload}: {text}"
            );
        }
        assert!(!home
            .path()
            .join(".local/state/fleet/worklog.jsonl")
            .exists());
    }
}

/// An incomplete command must fail before any host authority is consulted.
#[test]
fn push_grant_cli_reports_usage_for_missing_scope() {
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .env_clear()
        .args(["push-grant", "check"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(64));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        "usage: plangraph push-grant check --ref REF --item KEY --session SESSION"
    );
}
