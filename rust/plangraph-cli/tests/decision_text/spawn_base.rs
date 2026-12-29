use super::*;

const WAIVER_LOG: &str = "policy/waivers.md";
const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ORIGIN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const WAIVER_ARGS: &[&str] = &["check-spawn-base", "D-42", BASE, ORIGIN];

/// Exercise the same authority and scope failures on both decision sources.
fn waiver_cases() -> Vec<(String, Option<&'static str>)> {
    let row = format!(
        "| D-42 | demo | Source: operator Waives: spawn-base:{BASE} Origin: {ORIGIN} | router | |\n"
    );
    vec![
        (row.clone(), None),
        (row.replace('\n', "\r\n"), None),
        (String::new(), Some("empty")),
        (
            format!("| D-43 | demo | Withdraws D-42 |\n{row}"),
            Some("withdrawn"),
        ),
        (
            format!("~~~\n```\n~~~\n| D-43 | demo | Withdraws D-042 |\n{row}"),
            Some("withdrawn"),
        ),
        (
            format!("~~~\n```\n| D-43 | demo | Withdraws D-42 |\n~~~\n{row}"),
            None,
        ),
        (
            format!("{row}{}", row.replace("D-42", "D-042")),
            Some("ambiguous"),
        ),
        (
            format!("~~~\n```\n{row}"),
            Some("unclosed code fence in decision log at line 1"),
        ),
        (
            format!("{row}~~~~\n~~~\n| D-43 | demo | Withdraws D-42 |\n"),
            Some("unclosed code fence in decision log at line 2"),
        ),
        (row.replace("D-42", "D-43"), Some("missing")),
        (row.replace("D-42", "D-42b"), Some("missing")),
        (format!("```text\n{row}```\n"), Some("missing")),
        (
            row.replace("Source: operator", "Source: judge"),
            Some("operator"),
        ),
        (
            row.replace("Source: operator", "Non-Source: operator"),
            Some("operator"),
        ),
        (row.replace("spawn-base:", "other-scope:"), Some("base")),
        (row.replace(BASE, &format!("{BASE}0")), Some("base")),
        (row.replace(ORIGIN, BASE), Some("origin")),
        (row.replace(ORIGIN, &format!("{ORIGIN}0")), Some("origin")),
        (
            row.replace("Source: operator", "plain text | Source: operator"),
            Some("operator"),
        ),
    ]
}

/// A caller's global Git URL rules cannot redirect the authoritative read.
#[test]
fn spawn_base_waiver_ignores_global_origin_rewrites() {
    let root = tempfile::tempdir().unwrap();
    let (row, _) = &waiver_cases()[0];
    let withdrawn = format!("| D-43 | demo | Withdraws D-42 |\n{row}");
    let (repo, _) = data_repo_with_log(root.path(), WAIVER_LOG, &withdrawn);
    let other = root.path().join("other");
    fs::create_dir(&other).unwrap();
    let (_, impostor) = data_repo_with_log(&other, WAIVER_LOG, row);
    let origin = Command::new("git")
        .current_dir(&repo)
        .args(["config", "--local", "--get", "remote.origin.url"])
        .output()
        .unwrap();
    assert!(origin.status.success(), "{origin:?}");
    let origin = String::from_utf8(origin.stdout).unwrap();
    fs::write(
        root.path().join(".gitconfig"),
        format!(
            "[url \"{}\"]\n\tinsteadOf = {}\n",
            impostor.display(),
            origin.trim()
        ),
    )
    .unwrap();
    let path = repo.join(WAIVER_LOG);
    refused(
        decision_cli(
            root.path(),
            &[("PLANGRAPH_BASE_DECISIONS_FILE", path.to_str().unwrap())],
            WAIVER_ARGS,
        ),
        "withdrawn",
    );
}

/// A waiver prints no row text on either success or failure.
fn waiver_result(output: Output, reason: Option<&str>) {
    if let Some(reason) = reason {
        refused(output, reason);
    } else {
        assert!(output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
    }
}

/// Fetch the configured log path, ignoring both stale tracking state and local edits.
#[test]
fn spawn_base_waiver_reads_protected_log() {
    let cases = waiver_cases();
    let (local_operator, _) = &cases[0];
    for (text, reason) in &cases {
        let root = tempfile::tempdir().unwrap();
        let (repo, _) = data_repo_with_log(root.path(), WAIVER_LOG, text);
        let path = repo.join(WAIVER_LOG);
        if reason.is_some() {
            fs::write(&path, local_operator).unwrap();
        }
        waiver_result(
            decision_cli(
                root.path(),
                &[("PLANGRAPH_BASE_DECISIONS_FILE", path.to_str().unwrap())],
                WAIVER_ARGS,
            ),
            *reason,
        );
    }
}

/// Read current Keeper rows without consulting a configured log path.
#[test]
fn spawn_base_waiver_reads_keeper() {
    let root = tempfile::tempdir().unwrap();
    for (text, reason) in waiver_cases() {
        waiver_result(
            keeper_reply(root.path(), document(&text, false), WAIVER_ARGS),
            reason,
        );
    }
    let (row, _) = &waiver_cases()[0];
    refused(
        keeper_reply(root.path(), document(row, true), WAIVER_ARGS),
        "partial",
    );
}

/// An unreadable or incomplete authority cannot grant a spawn-base exception.
#[test]
fn spawn_base_waiver_refuses_unreadable_sources() {
    let root = tempfile::tempdir().unwrap();
    let (row, _) = &waiver_cases()[0];
    let (repo, origin) = data_repo_with_log(root.path(), WAIVER_LOG, row);
    let path = repo.join(WAIVER_LOG);
    fs::write(&path, row).unwrap();
    let settings = [("PLANGRAPH_BASE_DECISIONS_FILE", path.to_str().unwrap())];
    refused(
        decision_cli(root.path(), &[], WAIVER_ARGS),
        "PLANGRAPH_BASE_DECISIONS_FILE",
    );
    fs::rename(origin, root.path().join("offline.git")).unwrap();
    refused(
        decision_cli(root.path(), &settings, WAIVER_ARGS),
        "data origin",
    );
    refused(
        keeper_decision_cli(root.path(), "http://127.0.0.1:0", WAIVER_ARGS),
        "Keeper decision source",
    );
}
