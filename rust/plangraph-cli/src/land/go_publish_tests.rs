use super::*;

/// The exact serialized row survives read-back and a reused decision ID is refused.
#[test]
fn computed_row_readback_binds_the_ci_attempt() {
    let mut e = crate::land::go_verify_tests::green();
    e.manifest = "a".repeat(64);
    e.replay.manifest.clone_from(&e.manifest);
    e.delta.as_mut().unwrap().manifest.clone_from(&e.manifest);
    let keys = vec!["name:READY".to_owned()];
    let decision = cell(&e, &keys);
    let row = rows::table_row(42, "name", &decision);
    assert_eq!(readback(&row, "name", &decision, &e).unwrap(), Some(42));
    e.approvals[0].computed = computed(&decision, &e.repo).unwrap();
    assert!(go_verify::verify(&e, &Pins::protected().unwrap()).is_empty());
    let mut newer = e.clone();
    newer.ci.attempt += 1;
    newer.ci.latest_attempt += 1;
    for job in &mut newer.ci.jobs {
        job.attempt += 1;
    }
    assert_eq!(
        go_verify::verify(&newer, &Pins::protected().unwrap())[0].code,
        "approval_missing"
    );
    assert_eq!(
        readback(&row, "name", &cell(&newer, &keys), &newer).unwrap(),
        None
    );
    let duplicate = format!("{row}\n| D-42 | name | unrelated |");
    assert!(readback(&duplicate, "name", &decision, &e).is_err());
}

/// A moved decisions tip gets a fresh branch even if it allocated no new decision ID.
#[test]
fn computed_publication_branch_changes_with_its_bound_snapshot() {
    let row = rows::table_row(42, "fixture", "GO #7");
    let first = row_branch(42, 7, &"a".repeat(40), &row);
    assert_eq!(first, row_branch(42, 7, &"a".repeat(40), &row));
    assert_ne!(first, row_branch(42, 7, &"b".repeat(40), &row));
    assert_ne!(first, row_branch(42, 7, &"a".repeat(40), "another row"));
}
