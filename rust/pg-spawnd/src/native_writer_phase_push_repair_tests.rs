//! Native phase publication across competing policy staging and hook generations.
use super::*;

const PREVIOUS: &str = writer_publish::PREVIOUS_MANAGED_HOOK_VERSION;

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
    let old = generation(&host, PREVIOUS, true);
    let base = git_in(&host.cwd, &["rev-parse", "HEAD"]);
    let head = commit_fixture(&host.cwd, "fn main() {\n    println!(\"resumed\");\n}\n");
    let mut record = json!({
        "run_id": host.run_id, "run_kind": "native-codex", "status": "running",
        "cwd": host.cwd, "repo": host.repo, "cargo_build": pin,
        "base_sha": base, "final_head": head, "push_pending": head,
        "review": {"head": head, "verdict": "ACCEPT", "accepted_at": 1.0},
        "fast_checks": {"head": head, "status": "passed", "started_at": 2.0},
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

/// A native checkout placed through a configured drive alias can publish its exact head.
#[test]
fn native_phase_publication_repair_accepts_a_configured_drive_alias() {
    if super::super::super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let physical = directory.path().join("physical-drive");
    let alias = pg_worker_core::work_disks::configured_mounts()
        .pop()
        .unwrap();
    let work_root = pg_worker_core::work_disks::worktree_root(&alias);
    fs::create_dir_all(pg_worker_core::work_disks::worktree_root(&physical)).unwrap();
    symlink(&physical, alias).unwrap();
    let (mut host, _) = phase_fixture_at(directory.path(), true, Some(&work_root));
    assert!(host.cwd.starts_with(physical));
    generation(&host, writer_publish::MANAGED_HOOK_VERSION, false);
    let head = commit_fixture(&host.cwd, "fn main() {\n    println!(\"aliased\");\n}\n");
    assert_eq!(host.push(&head).unwrap().as_deref(), Some(BRANCH));
    assert_eq!(
        git_in(&directory.path().join("origin.git"), &["rev-parse", BRANCH]),
        head
    );
}

/// A saved writer with protocol 1 opens its next turn with upgraded hooks.
#[test]
fn native_phase_publication_repair_refreshes_before_a_resumed_turn() {
    if super::super::super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let (mut host, _) = phase_fixture(directory.path(), true);
    let old = generation(&host, PREVIOUS, true);
    let turn = directory.path().join("next-turn");
    write_ready_executable(
        &turn,
        format!(
            "#!/bin/sh\nset -e\n[ \"$PLANGRAPH_STAND_IN_SESSION\" = fixture-session ]\n\
             hooks=$(git rev-parse --git-path hooks)\n\
             [ \"$(cat \"$hooks/.managed-version\")\" = '{}' ]\n\
             printf 'SESSION: fixture-session\\n'\n",
            writer_publish::MANAGED_HOOK_VERSION,
        ),
    );
    let _turn = super::super::super::super::test_seam::install(
        Some(vec![turn.to_str().unwrap().to_owned()]),
        None,
    );
    assert_eq!(
        host.execute(Some("fixture-session"), "continue").unwrap(),
        "fixture-session"
    );
    assert_ne!(
        git_in(&host.cwd, &["rev-parse", "--git-path", "hooks"]),
        old.to_string_lossy()
    );
    let head = commit_fixture(&host.cwd, "fn main() {\n    println!(\"continued\");\n}\n");
    assert_eq!(host.push(&head).unwrap().as_deref(), Some(BRANCH));
}

/// Publish a sibling's next main commit without changing the writer's tracking ref yet.
fn next_main(directory: &Path, host: &Host, edit: impl FnOnce(&Path)) -> String {
    let sibling = directory.join("sibling");
    git_in(
        &host.repo,
        &[
            "worktree",
            "add",
            "--detach",
            sibling.to_str().unwrap(),
            "origin/main",
        ],
    );
    edit(&sibling);
    git_in(&sibling, &["add", "-A"]);
    git_in(
        &sibling,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "fixture main update\n\nWriter: codex run-fixture",
        ],
    );
    git_in(
        &directory.join("origin.git"),
        &[
            "fetch",
            "-q",
            sibling.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
    );
    git_in(&sibling, &["rev-parse", "HEAD"])
}

/// Upgrading an old copy accepts unchanged inputs inherited from protected history.
#[test]
fn native_phase_publication_repair_accepts_unrelated_protected_hook_drift() {
    if super::super::super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let (mut host, _) = phase_fixture(directory.path(), true);
    generation(&host, PREVIOUS, true);
    let head = commit_fixture(&host.cwd, "fn main() {\n    println!(\"inherited\");\n}\n");
    let latest = next_main(directory.path(), &host, |sibling| {
        for file in ["tools/ci_commit_gate.py", "tools/hooks/pre-push"] {
            writeln!(
                fs::OpenOptions::new()
                    .append(true)
                    .open(sibling.join(file))
                    .unwrap(),
                "# protected main update"
            )
            .unwrap();
        }
    });
    git_in(
        &directory.path().join("sibling"),
        &["fetch", "-q", "origin"],
    );
    assert_eq!(
        writer_publish::resolve_protected_base(&host.cwd).unwrap(),
        latest
    );
    assert_eq!(host.push(&head).unwrap().as_deref(), Some(BRANCH));
    assert_eq!(
        git_in(&directory.path().join("origin.git"), &["rev-parse", BRANCH]),
        head
    );
}

/// Refetch and check the newer main whether Git or legacy replay first observes it.
#[test]
fn native_phase_publication_repair_rechecks_main_movement_during_replay() {
    if super::super::super::super::isolate_publication_fixture() {
        return;
    }
    for trigger in ["advance-main-before-staging", "advance-main-before-legacy"] {
        let directory = tempfile::tempdir().unwrap();
        let (mut host, pin) = phase_fixture(directory.path(), true);
        generation(&host, writer_publish::MANAGED_HOOK_VERSION, false);
        let head = commit_fixture(&host.cwd, "fn main() {\n    println!(\"raced\");\n}\n");
        let old = writer_publish::resolve_protected_base(&host.cwd).unwrap();
        let latest = next_main(directory.path(), &host, |_| {});
        let marker = host.record_path.with_file_name(trigger);
        fs::write(&marker, directory.path().join("sibling").to_str().unwrap()).unwrap();
        assert_eq!(host.push(&head).unwrap().as_deref(), Some(BRANCH));
        assert!(!marker.exists());
        assert_eq!(
            git_in(&directory.path().join("origin.git"), &["rev-parse", BRANCH]),
            head
        );
        let prepared =
            fs::read_to_string(host.record_path.with_file_name("phase-prepared-bases")).unwrap();
        let expected = if trigger.ends_with("legacy") {
            format!("{old}\n{latest}\n")
        } else {
            format!("{latest}\n")
        };
        assert_eq!(prepared, expected);
        let report =
            fs::read_to_string(host.record_path.with_file_name("phase-preflight.log")).unwrap();
        assert_terminal_admissions(&report, &pin.primary, "completed");
    }
}

/// Refuse the push when no valid preparation can be made for the newer protected base.
#[test]
fn native_phase_publication_repair_refuses_missing_policy_after_main_moves() {
    if super::super::super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let (mut host, _) = phase_fixture(directory.path(), true);
    generation(&host, writer_publish::MANAGED_HOOK_VERSION, false);
    let head = commit_fixture(
        &host.cwd,
        "fn main() {\n    println!(\"unchanged policy required\");\n}\n",
    );
    next_main(directory.path(), &host, |sibling| {
        fs::remove_file(sibling.join("tools/check_new_code_lang.py")).unwrap();
    });
    fs::write(
        host.record_path
            .with_file_name("advance-main-before-legacy"),
        directory.path().join("sibling").to_str().unwrap(),
    )
    .unwrap();
    let error = host.push(&head).unwrap_err();
    assert!(
        error.contains("missing protected tools/check_new_code_lang.py"),
        "{error}"
    );
    assert!(git_in(
        &directory.path().join("origin.git"),
        &["for-each-ref", BRANCH]
    )
    .is_empty());
}

/// A recorded sibling worktree cannot acquire another run's hook upgrade.
#[test]
fn native_phase_publication_repair_refuses_a_different_registered_worktree() {
    if super::super::super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let (mut host, pin) = phase_fixture(directory.path(), true);
    let sibling = directory.path().join("unassigned");
    git_in(
        &host.repo,
        &[
            "worktree",
            "add",
            "--detach",
            sibling.to_str().unwrap(),
            "HEAD",
        ],
    );
    host.cwd = sibling;
    let old = generation(&host, PREVIOUS, true);
    fs::write(
        &host.record_path,
        json!({"run_id": host.run_id, "cargo_build": pin, "cwd": host.cwd, "repo": host.repo})
            .to_string(),
    )
    .unwrap();
    let head = commit_fixture(&host.cwd, "fn main() {}\n// sibling\n");
    let error = host.push(&head).unwrap_err();
    assert!(
        error.contains("checkout is not owned by this native run"),
        "{error}"
    );
    assert_eq!(
        git_in(&host.cwd, &["rev-parse", "--git-path", "hooks"]),
        old.to_string_lossy()
    );
    assert!(git_in(
        &directory.path().join("origin.git"),
        &["for-each-ref", BRANCH]
    )
    .is_empty());
}

/// An incomplete or symlinked managed pair cannot be refreshed or used to publish.
#[test]
fn native_phase_publication_repair_refuses_an_unsafe_or_missing_hook() {
    if super::super::super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let (mut host, _) = phase_fixture(directory.path(), true);
    let old = generation(&host, PREVIOUS, true);
    let head = commit_fixture(&host.cwd, "fn main() {}\n// unsafe\n");
    let push = old.join("pre-push");
    fs::remove_file(&push).unwrap();
    let error = host.push(&head).unwrap_err();
    assert!(error.contains("writer hooks missing or unsafe"), "{error}");
    symlink(old.join("commit-msg"), push).unwrap();
    let error = host.push(&head).unwrap_err();
    assert!(error.contains("writer hooks missing or unsafe"), "{error}");
    assert_eq!(
        git_in(&host.cwd, &["rev-parse", "--git-path", "hooks"]),
        old.to_string_lossy()
    );
    assert!(git_in(
        &directory.path().join("origin.git"),
        &["for-each-ref", BRANCH]
    )
    .is_empty());
}

/// A writer's own edit to the hook inputs cannot become the installed gate.
#[test]
fn native_phase_publication_repair_refuses_unchecked_installer_inputs() {
    if super::super::super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let (mut host, _) = phase_fixture(directory.path(), true);
    let old = generation(&host, PREVIOUS, true);
    let head = commit_fixture(&host.cwd, "fn main() {}\n// unchecked\n");
    fs::write(host.cwd.join("tools/ci_commit_gate.py"), []).unwrap();
    let error = host.push(&head).unwrap_err();
    assert!(
        error.contains("unchecked installer input tools/ci_commit_gate.py"),
        "{error}"
    );
    assert_eq!(
        git_in(&host.cwd, &["rev-parse", "--git-path", "hooks"]),
        old.to_string_lossy()
    );
    assert!(git_in(
        &directory.path().join("origin.git"),
        &["for-each-ref", BRANCH]
    )
    .is_empty());
}
