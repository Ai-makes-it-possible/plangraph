use super::*;

#[test]
fn cleanup_protects_the_enclosing_checkout_when_owner_is_omitted_or_different() {
    let fixture = tempfile::tempdir().unwrap();
    let repo = fixture.path().join("checkout");
    let candidate = repo.join("target");
    fs::create_dir_all(&candidate).unwrap();
    crate::git::git(&repo, &["init", "-q"]).unwrap();
    crate::git::git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://example.invalid/fixture/protected-owner.git",
        ],
    )
    .unwrap();
    let policy = Policy::from_entries(vec!["protected-owner".into()]).unwrap();
    let artifact = candidate.join("cache");
    fs::write(&artifact, "fixture").unwrap();
    for owner in [None, Some(fixture.path())] {
        assert_eq!(
            policy.check(&artifact, owner).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }
}
