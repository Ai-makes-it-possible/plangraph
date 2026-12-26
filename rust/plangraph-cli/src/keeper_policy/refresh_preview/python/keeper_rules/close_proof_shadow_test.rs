//! Verify shadow observations at the Keeper close boundary.
use super::*;
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;

#[test]
/// A preparation error on an ordinary item is recorded during the shadow.
fn close_proof_regression_shadow_records_unavailable_repository() {
    use crate::keeper_policy::refresh_preview::close_proof::Catalog;
    let Some(py) = interpreter_with(
        module_path!(),
        "close_proof_regression_shadow_records_unavailable_repository",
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
    let prepared = catalog.prepare(
        row.decode_json().unwrap(),
        None,
        None,
        Default::default(),
        false,
    );
    python::close_proof::fixture_prepared("demo:LAMPS", prepared);
    assert_eq!(
        python::close_proof::evaluate(&py, &fixture.store, &row, false).unwrap(),
        None
    );
    let lines = python::close_proof::shadow_lines();
    assert_eq!(lines[0]["state"], "would refuse");
    assert!(lines[0]["reason"]
        .as_str()
        .unwrap()
        .contains("item repository is unavailable"));
}
