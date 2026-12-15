use super::*;

/// Native base admission names an absent upstream independently of a transport failure.
#[test]
fn pin_base_names_missing_origin_main() {
    let dir = tempfile::tempdir().unwrap();
    let host = local_base_fixture(dir.path());
    let pin = "refs/plangraph/native/test/base";
    git_in(&host.repo, &["remote", "remove", "origin"]);
    assert_eq!(
        host.pin_base(pin).unwrap_err(),
        "base_stale: no_origin_main"
    );

    let empty = dir.path().join("empty-origin");
    fs::create_dir(&empty).unwrap();
    git_in(&empty, &["init", "-q", "--bare", "--template="]);
    git_in(
        &host.repo,
        &["remote", "add", "origin", empty.to_str().unwrap()],
    );
    assert_eq!(
        host.pin_base(pin).unwrap_err(),
        "base_stale: no_origin_main"
    );

    git_in(
        &host.repo,
        &["remote", "set-url", "origin", "unreachable-fixture"],
    );
    let error = host.pin_base(pin).unwrap_err();
    assert!(error.starts_with("command failed"), "{error}");
}
