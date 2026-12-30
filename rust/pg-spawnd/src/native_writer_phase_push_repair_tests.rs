//! Native phase publication across competing policy staging and hook generations.
use super::*;

/// Install a synthetic managed generation inside the fixture's worktree Git directory.
fn generation(host: &Host, version: &str, old: bool) -> std::path::PathBuf {
    let git_dir = git_in(&host.cwd, &["rev-parse", "--absolute-git-dir"]);
    let hooks = Path::new(&git_dir).join("pg-managed-hooks-original");
    fs::create_dir(&hooks).unwrap();
    let installer = host.state.join("tools/install-commit-msg");
    let mut hook = fs::read_to_string(installer)
        .unwrap()
        .replace(writer_publish::MANAGED_HOOK_VERSION, version);
    if old {
        hook = hook.replacen("#!/bin/sh\n", "#!/bin/sh\nexport PG_PHASE_OLD_COPY=1\n", 1);
    }
    for name in ["commit-msg", "pre-push"] {
        write_ready_executable(hooks.join(name), &hook);
    }
    fs::write(hooks.join(".managed-version"), version).unwrap();
    git_in(
        &host.cwd,
        &[
            "config",
            "--worktree",
            "core.hooksPath",
            hooks.to_str().unwrap(),
        ],
    );
    hooks
}

/// A competing exclusive holder that starts in Git cannot prevent the hook from checking policy.
#[test]
fn native_phase_publication_repair_survives_interstage_contention() {
    if super::super::super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let (mut host, pin) = phase_fixture(directory.path(), true);
    generation(&host, writer_publish::MANAGED_HOOK_VERSION, false);
    fs::write(host.state.join("tools/contend-before-staging"), []).unwrap();
    let head = commit_fixture(&host.cwd, "fn main() {\n    println!(\"contended\");\n}\n");
    assert_eq!(
        host.push(&head).as_ref().map(Option::as_deref),
        Ok(Some(BRANCH))
    );
    assert_eq!(
        git_in(&directory.path().join("origin.git"), &["rev-parse", BRANCH]),
        head
    );
    let report =
        fs::read_to_string(host.record_path.with_file_name("phase-preflight.log")).unwrap();
    assert_eq!(
        fs::read_to_string(host.record_path.with_file_name("phase-contended")).unwrap(),
        "exclusive\n"
    );
    assert_terminal_admissions(&report, &pin.primary, "completed");
    assert!(cargo_cache::try_exclusive_lease(&pin.primary)
        .unwrap()
        .is_some());
    assert!(crate::writer_control::mutation_guard(&host.record_path).is_ok());
}

/// Resume a reviewed green head from an already-armed older worktree without another turn.
#[test]
fn native_phase_publication_repair_refreshes_resumed_managed_copy() {
    if super::super::super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let (mut host, pin) = phase_fixture(directory.path(), true);
    let old = generation(&host, "plangraph-managed-writer-hooks/1", true);
    let base = git_in(&host.cwd, &["rev-parse", "HEAD"]);
    let head = commit_fixture(&host.cwd, "fn main() {\n    println!(\"resumed\");\n}\n");
    let mut record = json!({
        "run_id": host.run_id, "run_kind": "native-codex", "status": "running",
        "cwd": host.cwd, "repo": host.repo, "cargo_build": pin,
        "base_sha": base, "final_head": head, "push_pending": head,
        "review": {"head": head, "verdict": "ACCEPT"},
    });
    host.save(&record).unwrap();
    host.fast_checks(&head).unwrap();
    assert!(host.stamped(&head));
    record = crate::native_writer::run_resume(&mut host, record, "fixture-session", "retry push");
    assert_eq!(record["pushed"], BRANCH, "{record}");
    assert!(record["push_pending"].is_null());
    assert!(record["writer_turns"].is_null());
    assert_ne!(
        git_in(&host.cwd, &["rev-parse", "--git-path", "hooks"]),
        old.to_string_lossy(),
    );
    assert_eq!(
        git_in(&directory.path().join("origin.git"), &["rev-parse", BRANCH]),
        head
    );
    let report =
        fs::read_to_string(host.record_path.with_file_name("phase-preflight.log")).unwrap();
    assert_terminal_admissions(&report, &pin.primary, "completed");
}
