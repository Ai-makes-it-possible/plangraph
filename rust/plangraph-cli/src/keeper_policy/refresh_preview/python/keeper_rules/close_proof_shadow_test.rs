//! Verify shadow observations at the Keeper close boundary.
use super::*;
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;

#[test]
/// Only a readable main tree with no declaration can use the shadow.
fn close_proof_regression_shadow_refuses_unknown_declarations() {
    use crate::keeper_policy::refresh_preview::close_proof::Catalog;
    let Some(py) = interpreter_with(
        module_path!(),
        "close_proof_regression_shadow_refuses_unknown_declarations",
        |child| {
            child.env("PG_CLOSE_PROOF", "shadow 2099-12-31");
        },
    ) else {
        return;
    };
    start_daemon_without_serving(&py);
    let fixture = Fixture::unbound(&py);
    let row = fixture
        .store
        .method("_item", &[&py.text("demo:LAMPS").unwrap()])
        .unwrap();
    let catalog = Catalog::read(fixture.root.path().into(), None, false);
    let evaluate = || python::close_proof::evaluate(&py, &fixture.store, &row, false).unwrap();
    let prepare = |repo| {
        let prepared = catalog.prepare(
            row.decode_json().unwrap(),
            repo,
            Ok(None),
            Default::default(),
            false,
        );
        python::close_proof::fixture_prepared("demo:LAMPS", prepared);
    };
    let unprepared = evaluate();
    prepare(None);
    let unavailable = evaluate();
    let repo = tempfile::tempdir().unwrap();
    prepare(Some(repo.path()));
    let unreadable = evaluate();
    assert!(unprepared.unwrap().contains("no prepared close evidence"));
    assert!(unavailable
        .unwrap()
        .contains("item repository is unavailable"));
    assert!(unreadable
        .unwrap()
        .contains("required Git object is unavailable"));
    assert!(python::close_proof::shadow_lines().is_empty());

    let repo = pg_worker_core::git_test_support::main_checkout();
    let git = |args: &[&str]| {
        assert!(pg_worker_core::git_test_support::command(repo.path())
            .args(args)
            .status()
            .unwrap()
            .success());
    };
    prepare(Some(repo.path()));
    assert_eq!(evaluate(), None);
    assert_eq!(
        python::close_proof::shadow_lines()[0]["state"],
        "would refuse"
    );

    std::fs::create_dir(repo.path().join("acceptance.d")).unwrap();
    std::fs::write(
        repo.path().join("acceptance.d/LAMPS.toml"),
        "key = 'demo:LAMPS'\n[[checks]]\npoint = 'Works'\ntest = { file = 'tests/sample.rs', name = 'named' }\n",
    ).unwrap();
    git(&["add", "acceptance.d"]);
    git(&["commit", "-qm", "acceptance declaration"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    assert!(evaluate().unwrap().contains("changed during close"));
    prepare(Some(repo.path()));
    assert!(evaluate().is_some());
}
