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

/// The main update lands on alpha even when its patch was cherry-picked and extended there.
#[test]
fn alpha_main_sync_keeps_the_extended_cherry_pick() {
    let temp = tempfile::tempdir().unwrap();
    let origin = temp.path().join("origin");
    let local = temp.path().join("checkout");
    std::fs::create_dir(&origin).unwrap();
    std::fs::create_dir(&local).unwrap();
    g(&origin, &["init", "-q", "--bare"]);
    let repo = local.as_path();
    g(repo, &["init", "-q", "-b", "main"]);
    let commit = |content: &str, title: &str| {
        std::fs::write(repo.join("fixture"), content).unwrap();
        g(repo, &["add", "fixture"]);
        g(repo, &["commit", "-qm", title]);
        g(repo, &["rev-parse", "HEAD"])
    };
    let base = commit("old\n", "base");
    g(repo, &["checkout", "-qb", "alpha"]);
    let patch = commit("fixed\n", "hotfix");
    commit("extended fix\n", "extend hotfix");
    g(repo, &["checkout", "-q", "main"]);
    g(repo, &["cherry-pick", "-x", &patch]);
    let main = g(repo, &["rev-parse", "HEAD"]);
    assert_ne!(main, patch);
    assert!(super::git::is_ancestor(repo, &base, &main).unwrap());
    g(repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    g(repo, &["push", "origin", "main", "alpha"]);
    let result = super::alpha::sync_main(repo).unwrap().unwrap();
    assert_eq!(result.state, "integrated", "{:?}", result.conflicts);
    assert!(super::git::is_ancestor(repo, &main, &result.alpha).unwrap());
    assert_eq!(g(&origin, &["show", "alpha:fixture"]), "extended fix");
    assert_eq!(g(&origin, &["rev-parse", "alpha"]), result.alpha);
    assert!(super::alpha::sync_main(repo).unwrap().is_none());
}
