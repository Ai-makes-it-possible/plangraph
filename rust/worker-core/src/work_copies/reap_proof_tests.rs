//! The publication check of a clone proof: its Git call takes nothing from the caller and ends
//! by the stage deadline.

use super::{reap_proof::verify_disposable_until, CopyState, WorkCopy};
use crate::{git::git, testutil, work_disks::CheckoutKind, workspace_launch::git_worktree_path};
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// Names the fixture root for the test process that the parent starts.
const ROOT: &str = "PLANGRAPH_TEST_CLONE_PROOF_ROOT";

/// `root/source` and a managed clone of it that holds one commit the source does not have.
fn unpushed(root: &Path) {
    let source = root.join("source");
    std::fs::create_dir(&source).unwrap();
    git(&source, &["init", "-q", "-b", "main"]).unwrap();
    testutil::write(&source, "README.md", "base\n");
    testutil::commit_all(&source, "base");
    let checkout = root.join("sample/review/checkout");
    std::fs::create_dir_all(checkout.parent().unwrap()).unwrap();
    let clone = ["clone", "-q", "--no-local", "--"];
    let paths = [source.to_str().unwrap(), checkout.to_str().unwrap()];
    git(root, &[&clone[..], &paths].concat()).unwrap();
    testutil::write(&checkout, "work.txt", "unpushed\n");
    testutil::commit_all(&checkout, "unpushed");
}

/// The registry row of the ended clone below `root`.
fn row(root: &Path) -> WorkCopy {
    let base = git(&root.join("source"), &["rev-parse", "HEAD"]).unwrap();
    WorkCopy {
        host: "fixture".into(),
        project: "sample".into(),
        path: git_worktree_path(&root.join("sample/review/checkout")),
        repository: Some(git_worktree_path(&root.join("source"))),
        kind: CheckoutKind::Review,
        run_id: None,
        item_keys: Vec::new(),
        head: None,
        creation_head: Some(base),
        state: CopyState::Ended,
        size_bytes: 0,
        last_use: 0,
        present: true,
    }
}

/// Judge the clone below `root`, with `time` left for the stage.
fn judge(root: &Path, time: Duration) -> io::Result<()> {
    let end = Some(Instant::now() + time);
    verify_disposable_until(&row(root), &[root.to_path_buf()], end)
}

/// Run the calling test again, with `variables` set, over the fixture at `root`.
fn run_again(root: &Path, variables: &[(&str, PathBuf)]) {
    let name = std::thread::current().name().unwrap().to_owned();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name])
        .env(ROOT, root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .envs(variables.iter().map(|(key, value)| (key, value)))
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn a_callers_git_variables_do_not_publish_a_clones_commits() {
    if let Some(root) = std::env::var_os(ROOT) {
        let error = judge(Path::new(&root), Duration::from_secs(60)).unwrap_err();
        assert!(error.to_string().contains("unpushed commits"), "{error}");
        return;
    }
    let layout = tempfile::tempdir().unwrap();
    let root = layout.path().canonicalize().unwrap();
    unpushed(&root);
    let other = root.join("other");
    let paths = ["sample/review/checkout", "other"];
    git(
        &root,
        &["clone", "-q", "--no-local", "--", paths[0], paths[1]],
    )
    .unwrap();
    run_again(
        &root,
        &[
            ("GIT_DIR", other.join(".git")),
            ("GIT_OBJECT_DIRECTORY", other.join(".git/objects")),
        ],
    );
}

/// The stub passes every Git call on, except the publication check, which never answers.
#[cfg(unix)]
#[test]
fn a_hung_git_of_the_publication_check_ends_at_the_deadline() {
    const REAL_PATH: &str = "PLANGRAPH_TEST_REAL_PATH";
    if let Some(root) = std::env::var_os(ROOT) {
        let root = Path::new(&root);
        let start = Instant::now();
        let error = judge(root, Duration::from_secs(5)).unwrap_err();
        assert!(root.join("stalled").exists(), "not reached: {error}");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut, "{error}");
        assert!(start.elapsed() < Duration::from_secs(20));
        return;
    }
    let layout = tempfile::tempdir().unwrap();
    let root = layout.path().canonicalize().unwrap();
    unpushed(&root);
    let stub = root.join("stub");
    std::fs::create_dir(&stub).unwrap();
    let body = format!(
        "#!/bin/sh\ncase \"$*\" in *--stdin*) : > '{}'; exec sleep 30 ;; esac\n\
         exec env PATH=\"${REAL_PATH}\" git \"$@\"\n",
        root.join("stalled").display()
    );
    crate::executable_test_support::write_script(&stub, "git", &body);
    let inherited = std::env::var_os("PATH").unwrap();
    let dirs = std::iter::once(stub).chain(std::env::split_paths(&inherited));
    let path = std::env::join_paths(dirs).unwrap();
    run_again(
        &root,
        &[("PATH", path.into()), (REAL_PATH, inherited.into())],
    );
}
