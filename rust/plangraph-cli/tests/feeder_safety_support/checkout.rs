use pg_worker_core::{git_test_support, test_process::executable};
use serde_json::json;
use std::{env, fs, os::unix::fs::symlink, path::Path};

/// Provide the committed cards and Git executable needed by the isolated feeder CLI.
pub(crate) fn checkout_with_cards(cards: &[(&str, &str)]) -> tempfile::TempDir {
    let checkout = git_test_support::main_checkout();
    let root = checkout.path();
    let bin = root.join("bin");
    let specs = root.join("docs/specs");
    fs::create_dir(&bin).unwrap();
    fs::create_dir_all(&specs).unwrap();
    let git = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("git"))
        .find(|path| path.is_absolute() && executable(path))
        .expect("Git is required by feeder tests");
    symlink(git, bin.join("git")).unwrap();

    for &(key, source) in cards {
        let card = json!({"project":"plangraph","cards":{key:{"write_set":[source]}}});
        fs::write(specs.join(format!("{key}.card.yaml")), card.to_string()).unwrap();
        fs::write(specs.join(format!("{key}.md")), format!("# {key}\n")).unwrap();
    }
    land_specs(root);
    checkout
}

/// Publish fixture spec files to the checkout's landed tree.
pub(crate) fn land_specs(root: &Path) {
    land_files(root, &["docs/specs"]);
}

/// Commit fixture inputs before moving the remote ref that trial picks pin.
pub(crate) fn land_files(root: &Path, paths: &[&str]) {
    let output = git_test_support::command(root)
        .args(["add", "--"])
        .args(paths)
        .output()
        .unwrap();
    assert!(output.status.success(), "{paths:?}: {output:?}");
    for args in [
        &["commit", "-qm", "fixture inputs"][..],
        &["update-ref", "refs/remotes/origin/main", "HEAD"][..],
    ] {
        let output = git_test_support::command(root).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
}
