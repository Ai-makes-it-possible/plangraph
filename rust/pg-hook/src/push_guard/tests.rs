use super::{refusal_with, Scope};
use pg_worker_core::git_test_support;

const REF: &str = "refs/heads/lane/fixture";
const OWNER: &str = "writer-fixture";

/// The Bash scanner consults the authority only for the literal session and one positive branch.
#[test]
fn a_live_grant_allows_only_its_owner_and_unforced_branch() {
    let fixture = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q", "-b", "lane/fixture"][..],
        &["commit", "-qm", "base", "--allow-empty"][..],
    ] {
        let output = git_test_support::command(fixture.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
    let evaluate = |command: &str, owner: Option<&str>, active: bool| {
        let payload = serde_json::json!({
            "tool_name": "Bash",
            "cwd": fixture.path(),
            "session_id": owner,
            "tool_input": {"command": command}
        });
        refusal_with(&serde_json::to_vec(&payload).unwrap(), &|owner, scope| {
            (active && owner == OWNER && matches!(scope, Scope::Push { reference: REF, .. }))
                .then(|| REF.to_owned())
        })
    };

    for command in [
        "git push --no-verify origin HEAD:refs/heads/lane/fixture",
        "git push --no-verify origin 'refs/heads/lane/fixture'",
        "git push --no-veri origin lane/fixture",
        "git push --no-verify origin",
    ] {
        assert!(evaluate(command, Some(OWNER), true).is_none(), "{command}");
        assert!(evaluate(command, Some(OWNER), false).is_some(), "{command}");
        assert!(
            evaluate(command, Some("someone-else"), true).is_some(),
            "{command}"
        );
        assert!(evaluate(command, None, true).is_some(), "{command}");
    }
    for command in [
        "git push --no-verify origin HEAD:refs/heads/lane/fixture-extra",
        "git push --no-verify origin HEAD:refs/heads/lane/fixture HEAD:refs/heads/topic",
        "git push --no-verify --force-with-lease=refs/heads/lane/fixture origin lane/fixture",
        "git push --no-verify -f origin lane/fixture",
        "git push --no-verify origin +HEAD:refs/heads/lane/fixture",
        "git push --no-verify origin :refs/heads/lane/fixture",
        "git push --no-verify --delete origin refs/heads/lane/fixture",
        "git push --no-verify --follow-tags origin lane/fixture",
        "git push --no-verify --mirror origin",
        "git -c core.hooksPath=/dev/null push --no-verify origin lane/fixture",
        "git config remote.origin.mirror true; git push --no-verify origin lane/fixture",
        "git push --no-verify origin HEAD:$DESTINATION",
    ] {
        assert!(evaluate(command, Some(OWNER), true).is_some(), "{command}");
    }
    let tag = git_test_support::command(fixture.path())
        .args(["tag", "lane/fixture"])
        .output()
        .unwrap();
    assert!(tag.status.success(), "{tag:?}");
    assert!(evaluate("git push --no-verify origin", Some(OWNER), true).is_none());

    for args in [
        ["config", "remote.fixture.url", "/dev/null"],
        ["config", "remote.fixture.mirror", "true"],
    ] {
        let output = git_test_support::command(fixture.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
    assert!(evaluate("git push --no-verify", Some(OWNER), true).is_some());
}
