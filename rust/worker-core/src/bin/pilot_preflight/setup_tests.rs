use super::*;

/// Publication diagnostics distinguish a collision and permissions from missing hard-link support.
#[test]
fn hard_link_refusals_name_the_operation_that_failed() {
    assert_eq!(
        link_refusal(io::ErrorKind::AlreadyExists.into()),
        "allowlist already exists"
    );
    assert_eq!(link_refusal(io::ErrorKind::PermissionDenied.into()), FAILED);
    assert_eq!(link_refusal(io::ErrorKind::Unsupported.into()), LINK_FAILED);
}

/// A stop after the hard link models a publisher that dies before exposing the repo.
#[test]
fn interruption_after_allowlist_link_is_retryable() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let repo = root.path().join("repo");
    let allow = root.path().join("repo.cards.allow");
    let settings = Settings::new();
    let interrupted = std::panic::catch_unwind(|| {
        let _ = publish(&repo, &settings, |staged, destination| {
            assert!(staged.join(".git").is_dir());
            assert_eq!(destination, repo);
            assert_eq!(fs::read_to_string(&allow).unwrap(), CARDS);
            panic!("fixture interruption after link");
        });
    });
    let payload = interrupted.unwrap_err();
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"fixture interruption after link")
    );
    assert!(!repo.exists());
    assert!(setup_repo(&repo, &settings).is_ok());
    assert!(repo.join(".git").is_dir());
}
