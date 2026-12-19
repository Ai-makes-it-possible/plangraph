use super::*;

/// A fresh origin fetch precedes the same clean-checkout gate on every rollout host.
fn refuses_dirty_checkout(host: &str) {
    let fixture = Fixture::new();
    fixture.configure(host, host);
    fixture.checks(Some("success"));
    fs::write(fixture.repo.join("untracked-source"), "local changes").unwrap();
    let failure = fixture.run();
    assert_eq!(failure.status.code(), Some(1), "{failure:?}");
    let diagnostic = String::from_utf8_lossy(&failure.stderr);
    assert!(
        diagnostic.contains("checkout-freshness") && diagnostic.contains("local changes"),
        "{diagnostic}"
    );
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "origin/main"]),
        fixture.tip
    );
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.base
    );
    assert!(!fixture.home.join(".local/bin/fixture-bin").exists());
}

/// Controllers use the same on-disk checkout gate as other release hosts.
#[test]
fn controller_refuses_a_dirty_checkout() {
    refuses_dirty_checkout("fixture-controller");
}

/// Linux workers verify their own checkout before activation.
#[test]
fn linux_host_refuses_a_dirty_checkout() {
    refuses_dirty_checkout("fixture-linux");
}

/// The WSL guest verifies its checkout even when the same revision is green in CI.
#[test]
fn wsl_host_refuses_a_dirty_checkout() {
    refuses_dirty_checkout("fixture-wsl");
}
