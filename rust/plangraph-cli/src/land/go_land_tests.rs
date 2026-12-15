use super::go_land::{step, Mode};
use super::go_verify::Computed;
use super::go_verify_tests::{green, pins};

/// A legacy GO and a computed GO for another test attempt cannot authorize a landing.
#[test]
fn scheduled_landing_requires_the_computed_go_for_the_exact_tested_candidate() {
    let mut evidence = green();
    let pins = pins();
    let mut land = |_: &_| panic!("a refused train reached the merge operation");
    assert!(step(&evidence, &pins, Mode::Apply, 123, &mut land).is_err());

    evidence.approvals[0].computed = Some(Computed {
        base: evidence.base.clone(),
        tree: evidence.tree.clone(),
        manifest: evidence.manifest.clone(),
        run: evidence.ci.run_id,
        attempt: evidence.ci.attempt + 1,
    });
    assert!(step(&evidence, &pins, Mode::Apply, 123, &mut land).is_err());

    evidence.approvals[0].computed.as_mut().unwrap().attempt = evidence.ci.attempt;
    let observed = step(&evidence, &pins, Mode::Shadow, 123, &mut land).unwrap();
    assert_eq!(observed["outcome"], "would_land");
    assert_eq!(observed["head"], evidence.head);
    assert_eq!(observed["tree"], evidence.tree);
    assert_eq!(observed["at"], 123);

    let mut calls = 0;
    let applied = step(&evidence, &pins, Mode::Apply, 124, &mut |candidate| {
        calls += 1;
        assert_eq!(candidate, &evidence);
        Ok(())
    })
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(applied["outcome"], "landed");
}
