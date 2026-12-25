use super::*;
use pg_worker_core::git_test_support::{command, writer_clone, WriterClone};

/// Run fixture Git and return its trimmed output.
fn output(root: &Path, args: &[&str]) -> String {
    let output = command(root).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn steps(fixture: &WriterClone, directory: PathBuf) -> ShellSteps<SystemRunner> {
    ShellSteps {
        config: ShellConfig {
            repo_dir: fixture.clone.clone(),
            worktree_dir: directory,
            branch: "lane/x".into(),
            checks: Vec::new(),
            pr_title: "title".into(),
            pr_body: "body".into(),
        },
        runner: SystemRunner,
    }
}

#[test]
fn the_step_worktree_is_armed() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = writer_clone(directory.path());
    let base = output(&fixture.clone, &["rev-parse", "HEAD"]);
    let cargo = || std::process::Command::new(fixture.tools.join("cargo"));

    let refused = directory.path().join("refused");
    let missing = directory.path().join("no-hosts.json");
    let error = steps(&fixture, refused.clone())
        .armed_worktree(&base, &missing, cargo())
        .unwrap_err();
    assert!(error.contains("host registry"), "{error}");
    assert!(!refused.exists());
    assert_eq!(output(&fixture.clone, &["branch", "--list", "lane/x"]), "");

    let armed = directory.path().join("armed");
    steps(&fixture, armed.clone())
        .armed_worktree(&base, &fixture.registry, cargo())
        .unwrap();
    pg_worker_core::writer_publish::verify_managed_hooks(&armed).unwrap();
}
