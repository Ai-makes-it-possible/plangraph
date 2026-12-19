use super::build_tests::g;
use super::cli::run_inner;
use std::path::Path;

fn integrate(repo: &Path, head: &str) -> Result<Vec<String>, String> {
    let args = ["alpha", "--repo", repo.to_str().unwrap(), "--head", head].map(str::to_owned);
    run_inner(repo, &args, &|| panic!("fixture needs no Python"))
}

#[test]
fn alpha_keeps_both_writer_heads_and_retains_conflicts_in_the_outbox() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    g(repo, &["init", "-q", "-b", "main"]);
    g(repo, &["commit", "-qm", "base", "--allow-empty"]);
    let base = g(repo, &["rev-parse", "HEAD"]);

    let write = |file: &str, content: &str| {
        g(repo, &["checkout", "-q", "--detach", &base]);
        std::fs::write(repo.join(file), content).unwrap();
        g(repo, &["add", file]);
        g(repo, &["commit", "-qm", "writer change"]);
        g(repo, &["rev-parse", "HEAD"])
    };
    let first = write("first", "one");
    let second = write("second", "two");
    let conflict = write("first", "conflicting");

    std::thread::scope(|scope| {
        let a = scope.spawn(|| integrate(repo, &first));
        let b = scope.spawn(|| integrate(repo, &second));
        a.join().unwrap().unwrap();
        b.join().unwrap().unwrap();
    });
    let alpha = g(repo, &["rev-parse", "alpha"]);
    assert!(super::git::is_ancestor(repo, &first, &alpha).unwrap());
    assert!(super::git::is_ancestor(repo, &second, &alpha).unwrap());
    let finding = integrate(repo, &conflict).unwrap().join("\n");
    assert!(finding.contains("conflict"));
    assert!(finding.contains(&alpha));
    assert!(finding.contains(&conflict));
    assert_eq!(g(repo, &["rev-parse", "alpha"]), alpha);
    assert_eq!(
        g(
            repo,
            &[
                "rev-parse",
                &format!("refs/plangraph/alpha-outbox/{conflict}")
            ]
        ),
        conflict
    );
}

/// Competing destinations for the same docs-map source remain a Git conflict.
#[test]
fn review_regression_alpha_reports_conflicting_doc_remaps() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    g(repo, &["init", "-q", "-b", "main"]);
    let commit = |content: &str| {
        std::fs::write(repo.join(".docs-map"), content).unwrap();
        g(repo, &["add", ".docs-map"]);
        g(repo, &["commit", "-qm", "mapping"]);
        g(repo, &["rev-parse", "HEAD"])
    };
    let base = commit("source -> docs/start.md\n");
    g(repo, &["checkout", "-q", "--detach", &base]);
    let one = commit("source -> docs/one.md\n");
    g(repo, &["checkout", "-q", "--detach", &base]);
    let two = commit("source -> docs/two.md\n");
    integrate(repo, &one).unwrap();
    let before = g(repo, &["rev-parse", "alpha"]);
    let result = integrate(repo, &two).unwrap().join("\n");
    assert!(result.contains("\"state\":\"conflict\""), "{result}");
    assert_eq!(g(repo, &["rev-parse", "alpha"]), before);
}

/// A failed merge resolver leaves the original checkout ready to retry.
#[test]
fn review_regression_resolver_failure_aborts_merge() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    g(repo, &["init", "-q", "-b", "main"]);
    let commit = |content: &str| {
        std::fs::write(repo.join("content"), content).unwrap();
        g(repo, &["add", "content"]);
        g(repo, &["commit", "-qm", "change"]);
    };
    commit("base\n");
    g(repo, &["checkout", "-qb", "other"]);
    commit("theirs\n");
    g(repo, &["checkout", "-q", "main"]);
    commit("ours\n");
    let error = super::git::merge_with(
        repo,
        None,
        "other",
        "merge test",
        "2000-01-01T00:00:00Z",
        |_, _| Err("fixture resolver failed".into()),
    )
    .err()
    .unwrap();
    assert!(error.contains("fixture resolver failed"));
    assert_eq!(g(repo, &["status", "--porcelain"]), "");
    assert!(!repo.join(".git/MERGE_HEAD").exists());
}
