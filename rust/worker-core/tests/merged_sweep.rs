#![cfg(target_os = "linux")]
use pg_reap::{parse_porcelain, Facts};
use pg_worker_core::{
    disk_hygiene::Guards,
    merged_sweep::{eligible, remove, restore_row},
    sweep_facts::{facts, Claims, Protection, Pull},
};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, SystemTime},
};
fn git(repo: &Path, args: &[&str]) -> String {
    let out = pg_worker_core::git_test_support::command(repo)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn facts_fixture() -> Facts {
    serde_json::from_value(serde_json::json!({"idle_hours":24,"clean":true,"merged_into_main":true,"pushed":true,"failed":false,"has_claim":false,"live_run":false,"open_pr":false,"in_use_by_process":false,"in_use_by_unit":false,"is_clone_path":false})).unwrap()
}
#[test]
fn merged_sweep_uses_pg_reap_and_never_applies_dirty_backup_rule() {
    let trees = parse_porcelain("worktree /main\nHEAD abc\nbranch refs/heads/main\n\nworktree /tree\nHEAD def\nbranch refs/heads/topic\n").unwrap();
    let mut facts = facts_fixture();
    assert!(eligible(&trees[1], &facts, &trees));
    facts.clean = false;
    facts.idle_hours = 999;
    assert!(!eligible(&trees[1], &facts, &trees));
    for key in [
        "has_claim",
        "live_run",
        "open_pr",
        "in_use_by_process",
        "in_use_by_unit",
        "is_clone_path",
    ] {
        let mut row = serde_json::json!({"idle_hours":24,"clean":true,"merged_into_main":true,"pushed":true,"failed":false,"has_claim":false,"live_run":false,"open_pr":false,"in_use_by_process":false,"in_use_by_unit":false,"is_clone_path":false});
        row[key] = true.into();
        assert!(
            !eligible(&trees[1], &serde_json::from_value(row).unwrap(), &trees),
            "{key}"
        );
    }
    facts = facts_fixture();
    facts.pushed = false;
    assert!(!eligible(&trees[1], &facts, &trees));
    facts = facts_fixture();
    facts.idle_hours = 23;
    assert!(!eligible(&trees[1], &facts, &trees));
    assert!(!eligible(&trees[0], &facts_fixture(), &trees));
}
#[test]
fn merged_sweep_nested_merge_live_facts_and_safe_removal() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    fs::write(repo.join("one"), "one").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "initial"]);
    let tree = tmp.path().join("tree");
    git(
        &repo,
        &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
    );
    fs::write(tree.join("two"), "two").unwrap();
    git(&tree, &["add", "."]);
    git(&tree, &["commit", "-qm", "topic"]);
    git(&repo, &["checkout", "-qb", "batch"]);
    git(&repo, &["merge", "--no-ff", "topic", "-m", "batch merge"]);
    git(&repo, &["checkout", "main"]);
    git(&repo, &["merge", "--no-ff", "batch", "-m", "outer merge"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let trees = parse_porcelain(&git(&repo, &["worktree", "list", "--porcelain"])).unwrap();
    let current = &trees[1];
    let mut protection = Protection {
        guards: Guards::default(),
        claims: Claims {
            paths: vec![],
            branches: vec![],
            unbound_runs: 0,
        },
        units: vec![],
        unit_refs: vec![],
        cwds: vec![],
    };
    let now = SystemTime::now() + Duration::from_secs(90000);
    let f = facts(&repo, current, &protection, &[], now).unwrap();
    assert!(f.merged_into_main && f.pushed && eligible(current, &f, &trees));
    protection.cwds.push(tree.join("sub"));
    assert!(!eligible(
        current,
        &facts(&repo, current, &protection, &[], now).unwrap(),
        &trees
    ));
    protection.cwds.clear();
    protection.units.push(tree.clone());
    assert!(!eligible(
        current,
        &facts(&repo, current, &protection, &[], now).unwrap(),
        &trees
    ));
    protection.units.clear();
    protection.claims.branches.push("topic".into());
    assert!(!eligible(
        current,
        &facts(&repo, current, &protection, &[], now).unwrap(),
        &trees
    ));
    protection.claims.branches.clear();
    let open = Pull {
        number: 7,
        state: "OPEN".into(),
        sha: current.head.clone(),
    };
    assert!(!eligible(
        current,
        &facts(&repo, current, &protection, &[open], now).unwrap(),
        &trees
    ));
    let row = restore_row(&repo, current, Some(7));
    assert!(row.contains(&format!("\t{}\t7\n", current.head)));
    fs::write(tree.join("dirty"), "valuable").unwrap();
    assert!(remove(&repo, current).is_err());
    assert!(tree.join("dirty").exists());
    fs::remove_file(tree.join("dirty")).unwrap();
    remove(&repo, current).unwrap();
    assert!(!tree.exists());
    assert!(!git(&repo, &["branch", "--list", "topic"]).contains("topic"));
}
#[test]
fn merged_sweep_missing_reader_and_pinned_names_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    assert!(Protection::load(&pins, tmp.path(), None).is_err());
    assert!(Guards::default().protects(Path::new("/tmp/plangraph-md-sync")));
    assert!(Guards::default().protects(Path::new("/tmp/live-keeper")));
}
#[test]
fn unrecognized_run_status_refuses_all_protection_authority() {
    let tmp = tempfile::tempdir().unwrap();
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let record = tmp.path().join("runs/future/record.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(
        record,
        serde_json::json!({"status":"future-terminal", "checkout":tmp.path().join("elsewhere")})
            .to_string(),
    )
    .unwrap();
    assert!(Guards::load(&pins, tmp.path()).is_err());
}

#[test]
fn relocated_run_roots_still_require_readable_terminal_ownership() {
    use pg_worker_core::sweep_facts::terminal_run;
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    let native = tmp.path().join("relocated-runs");
    let legacy = tmp.path().join("relocated-worktrees");
    for path in [&state, &repo, &native, &legacy] {
        fs::create_dir(path).unwrap();
    }
    symlink(&native, state.join("runs")).unwrap();
    symlink(&legacy, state.join("worktrees")).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    fs::write(repo.join("one"), "one").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "initial"]);
    for (path, record) in [
        (
            state.join("runs/native/worktree"),
            native.join("native/record.json"),
        ),
        (
            state.join("worktrees/attempt"),
            native.join("owner/record.json"),
        ),
    ] {
        git(
            &repo,
            &["worktree", "add", "--detach", path.to_str().unwrap()],
        );
        let trees = parse_porcelain(&git(&repo, &["worktree", "list", "--porcelain"])).unwrap();
        let resolved = path.canonicalize().unwrap();
        assert!(trees.iter().any(|tree| Path::new(&tree.path) == resolved));
        assert!(
            terminal_run(&state, &resolved).is_err(),
            "orphan must protect"
        );
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        for status in ["running", "completed"] {
            fs::write(
                &record,
                serde_json::json!({"status":status,"checkout":resolved}).to_string(),
            )
            .unwrap();
            assert_eq!(
                terminal_run(&state, &resolved).is_ok(),
                status == "completed"
            );
        }
        fs::write(&record, "unreadable record").unwrap();
        assert!(terminal_run(&state, &resolved).is_err());
        // Leave a valid unrelated native record while testing legacy ownership.
        fs::write(
            &record,
            serde_json::json!({"status":"completed","checkout":resolved}).to_string(),
        )
        .unwrap();
    }
}

#[test]
fn merged_sweep_cli_refuses_conflicting_flags() {
    let output = Command::new(env!("CARGO_BIN_EXE_pg-worktree-sweep"))
        .args(["--apply", "--dry-run"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("conflicting"));
}

/// A `gh` that records its arguments and lists (number, state, head digit, from a fork).
fn fake_pulls(rows: &[(u64, &str, &str, bool)]) -> String {
    let rows: Vec<_> = rows
        .iter()
        .map(|(number, state, digit, fork)| {
            serde_json::json!({"number":number, "state":state, "headRefOid":digit.repeat(40),
                "isCrossRepository":fork})
        })
        .collect();
    format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\nprintf '%s\\n' '{}'\n",
        serde_json::Value::from(rows)
    )
}

#[test]
#[serial_test::serial]
fn sha_shaped_branches_keep_branch_pr_authority() {
    let tmp = tempfile::tempdir().unwrap();
    let gh = tmp.path().join("gh");
    pg_worker_core::executable_test_support::write_private_executable(
        &gh,
        fake_pulls(&[
            (1, "OPEN", "a", false),
            (2, "OPEN", "b", false),
            (3, "CLOSED", "a", true),
            (4, "OPEN", "a", true),
        ]),
    );
    let original = std::env::var_os("PATH");
    let mut paths = vec![tmp.path().to_path_buf()];
    paths.extend(std::env::split_paths(
        original.as_deref().unwrap_or_default(),
    ));
    std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
    let sha = "a".repeat(40);
    let branch = pg_worker_core::sweep_facts::pulls(tmp.path(), &format!("refs/heads/{sha}"));
    let branch_args = fs::read_to_string(gh.with_extension("args"));
    let detached = pg_worker_core::sweep_facts::pulls(tmp.path(), &sha);
    let detached_args = fs::read_to_string(gh.with_extension("args"));
    match original {
        Some(value) => std::env::set_var("PATH", value),
        None => std::env::remove_var("PATH"),
    }
    // A fork's finished pull request says nothing here; its open one still vetoes.
    let numbers = |pulls: Vec<pg_worker_core::sweep_facts::Pull>| {
        pulls.iter().map(|pull| pull.number).collect::<Vec<_>>()
    };
    assert_eq!(numbers(branch.unwrap()), [1, 2, 4]);
    let detached = detached.unwrap();
    assert_eq!(numbers(detached), [1, 4]);
    assert!(branch_args.unwrap().contains(&format!("--head\n{sha}\n")));
    let args = detached_args.unwrap();
    assert!(args.contains("--state\nopen\n"));
    assert!(!args.contains("--search") && !args.contains("--head"));
}

/// The sweeper path and the cleanup verb share one delete door: an open PR that uses the ref as
/// its BASE (a stacked child of a closed parent) blocks the push; once it closes the push goes.
#[test]
#[serial_test::serial]
fn lane_delete_refuses_a_ref_that_is_the_base_of_an_open_pull() {
    use pg_worker_core::lane_delete::{delete, Outcome};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let bare = root.join("origin.git");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    let work = root.join("work");
    git(
        &root,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            work.to_str().unwrap(),
        ],
    );
    fs::write(work.join("a.txt"), "a\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "base"]);
    git(
        &work,
        &["push", "-q", "origin", "HEAD:refs/heads/lane/parent"],
    );
    git(
        &work,
        &["config", "remote.origin.plangraph-lane-delete", "app"],
    );
    let sha = git(&work, &["rev-parse", "HEAD"]).trim().to_string();
    let record = root.join("restore.tsv");
    fs::write(&record, "repo\tpath\tbranch\tsha\tPR\n").unwrap();
    let gh = root.join("bin/gh");
    fs::create_dir_all(gh.parent().unwrap()).unwrap();
    // More stacked children than any one page holds, all of them on the same base.
    let rows: Vec<String> = (0..1200)
        .map(|n| {
            format!(r#"{{"number":{n},"headRefName":"lane/child-{n}","baseRefName":"lane/parent","headRefOid":"1111111111111111111111111111111111111111"}}"#)
        })
        .collect();
    fs::write(gh.with_extension("base"), format!("[{}]", rows.join(","))).unwrap();
    // Like the real `gh`, at most `--limit` rows come back, 30 without it.
    pg_worker_core::executable_test_support::write_private_executable(
        &gh,
        r##"#!/bin/sh
limit=30; last=
for arg in "$@"; do [ "$last" = --limit ] && limit="$arg"; last="$arg"; done
case "$*" in *--base*) awk -v n="$limit" '{ s = s $0 } END { c = split(s, row, /\},\{/); if (c <= n) { print s; exit } out = row[1]; for (i = 2; i <= n; i++) out = out "},{" row[i]; print out "}]" }' "$0.base" ;; *) echo '[]' ;; esac
"##,
    );
    let original = std::env::var_os("PATH");
    let mut paths = vec![gh.parent().unwrap().to_path_buf()];
    paths.extend(std::env::split_paths(
        original.as_deref().unwrap_or_default(),
    ));
    std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
    let reference = "refs/heads/lane/parent";
    let listed =
        pg_worker_core::lane_delete::open_pulls(&work, None, Some(("--base", "lane/parent")));
    let blocked = delete(&work, "origin", reference, &sha, &record);
    let still = git(&bare, &["rev-parse", reference]);
    fs::write(gh.with_extension("base"), "[]").unwrap();
    let freed = delete(&work, "origin", reference, &sha, &record);
    match original {
        Some(value) => std::env::set_var("PATH", value),
        None => std::env::remove_var("PATH"),
    }
    assert_eq!(listed.unwrap().len(), 1200);
    let error = blocked.unwrap_err().to_string();
    assert!(error.contains("protected: open-pr-base"), "{error}");
    assert_eq!(still.trim(), sha);
    assert_eq!(freed.unwrap(), Outcome::Deleted);
    assert!(fs::read_to_string(&record).unwrap().contains(&sha));
}

/// A folder whose pull request was squash-merged is merged only while its head is the merged one.
#[test]
fn merged_sweep_treats_a_squash_merged_head_as_merged_and_keeps_later_commits() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    fs::write(repo.join("one"), "one").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "initial"]);
    let tree = tmp.path().join("tree");
    git(
        &repo,
        &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
    );
    fs::write(tree.join("two"), "two").unwrap();
    git(&tree, &["add", "."]);
    git(&tree, &["commit", "-qm", "topic"]);
    let merged_head = git(&tree, &["rev-parse", "HEAD"]).trim().to_string();
    git(&repo, &["merge", "--squash", "topic"]);
    git(&repo, &["commit", "-qm", "squash of topic"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let trees = parse_porcelain(&git(&repo, &["worktree", "list", "--porcelain"])).unwrap();
    let protection = Protection {
        guards: Guards::default(),
        claims: Claims {
            paths: vec![],
            branches: vec![],
            unbound_runs: 0,
        },
        units: vec![],
        unit_refs: vec![],
        cwds: vec![],
    };
    let now = SystemTime::now() + Duration::from_secs(90000);
    let pull = |state: &str, sha: &str| Pull {
        number: 9,
        state: state.into(),
        sha: sha.into(),
    };
    let unmerged = facts(&repo, &trees[1], &protection, &[], now).unwrap();
    assert!(
        !unmerged.merged_into_main,
        "no merged pull request, no proof"
    );
    let closed = [pull("CLOSED", &merged_head)];
    let facts_closed = facts(&repo, &trees[1], &protection, &closed, now).unwrap();
    assert!(
        !facts_closed.merged_into_main,
        "a closed pull request is no proof"
    );
    let merged = [pull("MERGED", &merged_head)];
    let proven = facts(&repo, &trees[1], &protection, &merged, now).unwrap();
    assert!(proven.merged_into_main && proven.pushed && eligible(&trees[1], &proven, &trees));
    fs::write(tree.join("three"), "three").unwrap();
    git(&tree, &["add", "."]);
    git(&tree, &["commit", "-qm", "after the merge"]);
    let trees = parse_porcelain(&git(&repo, &["worktree", "list", "--porcelain"])).unwrap();
    let later = facts(&repo, &trees[1], &protection, &merged, now).unwrap();
    assert!(
        !later.merged_into_main,
        "a commit after the merged head stays"
    );
}

/// A repository whose `topic` worktree was squash-merged into the pushed main, under `parent`.
struct Squashed {
    _tmp: tempfile::TempDir,
    repo: std::path::PathBuf,
    root: std::path::PathBuf,
    state: std::path::PathBuf,
    tree: std::path::PathBuf,
    head: String,
}

fn squashed(parent: &str) -> Squashed {
    let tmp = tempfile::tempdir().unwrap();
    let origin = tmp.path().join("origin.git");
    git(
        tmp.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            origin.to_str().unwrap(),
        ],
    );
    let repo = tmp.path().join("repo");
    git(
        tmp.path(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            repo.to_str().unwrap(),
        ],
    );
    git(&repo, &["checkout", "-qb", "main"]);
    fs::write(repo.join("one"), "one").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "initial"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let root = tmp.path().join("roots");
    let tree = root.join(parent).join("tree");
    fs::create_dir_all(tree.parent().unwrap()).unwrap();
    git(
        &repo,
        &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
    );
    fs::write(tree.join("two"), "two").unwrap();
    git(&tree, &["add", "."]);
    git(&tree, &["commit", "-qm", "topic"]);
    let head = git(&tree, &["rev-parse", "HEAD"]).trim().to_string();
    git(&repo, &["merge", "--squash", "topic"]);
    git(&repo, &["commit", "-qm", "squash of topic"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let state = tmp.path().join("state");
    let root = root.canonicalize().unwrap();
    let tree = root.join(parent).join("tree");
    Squashed {
        _tmp: tmp,
        repo,
        root,
        state,
        tree,
        head,
    }
}

/// One `--apply` pass with a merged pull request recorded at `pull_head`.
fn apply_pass(fx: &Squashed, pull_head: &str, cwds: Vec<std::path::PathBuf>) -> String {
    let pins = fx.state.join("pins.json");
    fs::create_dir_all(&fx.state).unwrap();
    fs::write(&pins, "[]").unwrap();
    let roots = [fx.root.clone()];
    let options = pg_worker_core::merged_sweep::Options {
        repo: &fx.repo,
        roots: &roots,
        targets: &[],
        remote_targets: &[],
        idle_minutes: 0,
        pins: &pins,
        state: &fx.state,
        claims_reader: Some(Path::new("/unused")),
        apply: true,
        include_merged: false,
        delete_remote: false,
    };
    pg_worker_core::merged_sweep::run_with_authority(&options, |_, _| {
        Ok((
            Protection {
                guards: Guards::default(),
                claims: Claims {
                    paths: vec![],
                    branches: vec![],
                    unbound_runs: 0,
                },
                units: vec![],
                unit_refs: vec![],
                cwds: cwds.clone(),
            },
            vec![Pull {
                number: 5,
                state: "MERGED".into(),
                sha: pull_head.into(),
            }],
        ))
    })
    .unwrap()
}

/// After the merge the apply pass removes the folder and its branch and writes the restore list.
#[test]
fn apply_removes_the_folder_and_branch_of_a_merged_pull_request_with_a_restore_row() {
    let fx = squashed("work");
    let report = apply_pass(&fx, &fx.head.clone(), vec![]);
    assert!(report.contains("removed "), "{report}");
    assert!(!fx.tree.exists());
    assert!(git(&fx.repo, &["branch", "--list", "topic"])
        .trim()
        .is_empty());
    let restore: Vec<_> = fs::read_dir(fx.state.join("sweep")).unwrap().collect();
    assert_eq!(restore.len(), 1);
    let row = fs::read_to_string(restore[0].as_ref().unwrap().path()).unwrap();
    assert!(row.contains(&fx.head) && row.contains("\t5\n"), "{row}");
}

/// A pull request recorded at another head than the folder's head proves nothing.
#[test]
fn apply_keeps_a_folder_whose_head_is_not_the_merged_pull_head() {
    let fx = squashed("work");
    let report = apply_pass(&fx, &"1".repeat(40), vec![]);
    assert!(fx.tree.exists(), "{report}");
    fs::write(fx.tree.join("three"), "three").unwrap();
    git(&fx.tree, &["add", "."]);
    git(&fx.tree, &["commit", "-qm", "later local work"]);
    let report = apply_pass(&fx, &fx.head.clone(), vec![]);
    assert!(fx.tree.exists(), "{report}");
    assert!(report.contains("protected "), "{report}");
}

/// Uncommitted, untracked work and a process inside both keep the folder.
#[test]
fn apply_keeps_a_folder_with_uncommitted_untracked_work_or_a_process_inside() {
    let fx = squashed("work");
    fs::write(fx.tree.join("untracked"), "x").unwrap();
    apply_pass(&fx, &fx.head.clone(), vec![]);
    assert!(fx.tree.join("untracked").exists());
    fs::remove_file(fx.tree.join("untracked")).unwrap();
    fs::write(fx.tree.join("two"), "edited").unwrap();
    apply_pass(&fx, &fx.head.clone(), vec![]);
    assert_eq!(fs::read_to_string(fx.tree.join("two")).unwrap(), "edited");
    git(&fx.tree, &["checkout", "--", "two"]);
    apply_pass(&fx, &fx.head.clone(), vec![fx.tree.join("sub")]);
    assert!(fx.tree.exists(), "a process inside keeps the folder");
}

/// Nothing below a basic-analysis folder is touched, at any path.
#[test]
fn apply_never_touches_a_basic_analysis_folder() {
    for parent in [
        "basic-analysis",
        "notes-basic-analysis-data",
        "basic_analysis",
    ] {
        let fx = squashed(parent);
        let report = apply_pass(&fx, &fx.head.clone(), vec![]);
        assert!(fx.tree.exists(), "{parent}: {report}");
    }
}
