use super::*;
#[path = "../../test_support/python.rs"]
mod test_python;

/// Run Git in a temporary repository whose real hooks and configuration are isolated.
fn git(root: &Path, args: &[&str]) -> String {
    let output = crate::git_test_support::command(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

/// Removing managed markers in the outgoing worktree cannot disable publication checks.
#[test]
fn writer_provenance_push_keeps_policy_when_markers_are_removed() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-b", "main"]);
    let markers = [LEGACY_HOOK, "rust/pg-spawnd/Cargo.toml"];
    for marker in markers {
        let path = root.join(marker);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap();
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "protected base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", MAIN, &base]);
    git(root, &["rm", markers[0], markers[1]]);
    assert!(is_managed_repository(root));
}

/// Candidate policy edits cannot change the exact-head trailer, new-code or scrub result.
#[test]
fn writer_provenance_push_runs_exact_candidate_checks() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-b", "main"]);
    for (path, bytes) in [
        (
            TRAILERS,
            include_bytes!("../../../tools/ci_commit_gate.py").as_slice(),
        ),
        (EXEMPT, b""),
        (
            NEW_CODE,
            include_bytes!("../../../tools/check_new_code_lang.py").as_slice(),
        ),
        (
            SCRUB,
            include_bytes!("../../../tools/split/scrub_check.py").as_slice(),
        ),
        (
            "tools/split/make_public.py",
            include_bytes!("../../../tools/split/make_public.py").as_slice(),
        ),
        (SCRUB_RULES[0], b""),
        (SCRUB_RULES[1], b""),
    ] {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "protected base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", MAIN, &base]);
    assert_eq!(resolve_protected_base(root).unwrap(), base);
    let checkout = detached(root, &base).unwrap();
    let executable = root.join("fixture-policy");
    crate::executable_test_support::write_ready_executable(
        &executable,
        b"#!/bin/sh\nif [ -f rejected.txt ]; then echo 'fixture language refusal' >&2; exit 23; fi\nexit 0\n",
    );
    let record = Record {
        repository: git_identity(root).unwrap(),
        checkout: checkout.path().into(),
        base: base.clone(),
        digest: digest(&executable).unwrap(),
        executable,
    };
    let saved = checkout.path().join(".git/writer-policy.json");
    record_io::atomic_write_private(&saved, &serde_json::to_vec(&record).unwrap()).unwrap();
    let python = PathBuf::from(test_python::command().get_program());
    let run = |head: &str| check_prepared(root, &base, head, "origin", &python, &saved);
    fs::write(root.join(TRAILERS), "# candidate trailer policy\n").unwrap();
    fs::write(root.join(NEW_CODE), "# candidate language policy\n").unwrap();
    fs::write(root.join(SCRUB), "# candidate scrub policy\n").unwrap();
    git(root, &["add", "tools"]);
    git(root, &["commit", "-qm", "missing attribution"]);
    assert!(run(&git(root, &["rev-parse", "HEAD"]))
        .unwrap_err()
        .contains("missing Writer trailer"));
    fs::write(root.join("rejected.txt"), "fixture\n").unwrap();
    git(root, &["add", "rejected.txt"]);
    let amended = [
        "commit",
        "--amend",
        "-qm",
        "candidate\n\nGate-Edit: D-7381\nWriter: codex",
    ];
    git(root, &amended);
    assert!(run(&git(root, &["rev-parse", "HEAD"]))
        .unwrap_err()
        .contains("fixture language refusal"));
    git(root, &["rm", "rejected.txt"]);
    let marker = format!("/{}/fixture-account/file\n", "home");
    fs::write(root.join("readme.txt"), &marker).unwrap();
    git(root, &["add", "readme.txt"]);
    git(root, &amended);
    assert!(run(&git(root, &["rev-parse", "HEAD"]))
        .unwrap_err()
        .contains("home-path"));
    fs::write(root.join("readme.txt"), "public description\n").unwrap();
    git(root, &["add", "readme.txt"]);
    git(root, &amended);
    let head = git(root, &["rev-parse", "HEAD"]);
    fs::write(root.join("readme.txt"), marker).unwrap();
    let (_, checks) = run(&head).unwrap();
    assert_eq!(
        checks
            .iter()
            .map(|check| check.label.as_str())
            .collect::<Vec<_>>(),
        ["ci-commit-gate", "check-new-code-lang", "scrub-check",]
    );
    fs::write(&record.executable, "changed").unwrap();
    assert!(run(&head).unwrap_err().contains("stale protected policy"));
}
