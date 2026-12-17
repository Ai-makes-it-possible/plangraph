use pg_train_model::*;
#[path = "protocol.rs"]
#[allow(dead_code)]
mod support;
use support::*;

// Scope selection is made before any review vote has arrived.
fn setup(
    model: &mut Model,
    train: u64,
    head: u64,
    changed: bool,
) -> (Candidate, Vec<AuditAssignment>) {
    if train == 1 {
        install(model, batch(1, vec![input(1, 11, None)]));
    }
    let picked = model.freeze(train, 1).unwrap();
    let beta = candidate(model, train, 10, head, picked);
    let mut scopes: Vec<_> = (1..=360)
        .map(|id| scope(id, PathClass::Ordinary, &[Change::Source]))
        .collect();
    if changed {
        for scope in &mut scopes {
            scope.hunks.push(1_000);
        }
    }
    scopes.push(scope(999, PathClass::Integration, &[Change::Source]));
    bind(model, &beta, scopes);
    let assigned = model
        .sample_audits(beta.binding, 1, &[Family(3), Family(4)])
        .unwrap();
    (beta, assigned)
}

fn scope(id: u64, class: PathClass, changes: &[Change]) -> ScopeInput {
    let mut scope = support::scope(id, class);
    scope.changes = changes.iter().copied().collect();
    scope.targets = [1].into();
    scope
}

fn bind(model: &mut Model, beta: &Candidate, scopes: Vec<ScopeInput>) {
    model
        .bind_manifest(manifest_input(beta.clone(), scopes))
        .unwrap();
}

fn cover(model: &mut Model, beta: &Candidate) {
    for row in model.reuse_report(beta.binding).unwrap() {
        for family in 1..=row.missing as u64 {
            model
                .record_vote(vote(
                    model,
                    beta.binding,
                    row.scope.0,
                    family,
                    beta.binding.head * 10_000 + row.scope.0 * 10 + family,
                ))
                .unwrap();
        }
    }
    gate(model, beta);
}

fn receipt(assignment: AuditAssignment, verdict: Verdict, high: bool, at: u64) -> AuditReceipt {
    AuditReceipt {
        assignment: assignment.id,
        original: assignment.original,
        version: assignment.version,
        family: assignment.family,
        serving: assignment.family,
        witnessed: true,
        verdict,
        high,
        at,
    }
}

#[test]
fn tier_scope_and_gate_matrix() {
    use Change::*;
    use PathClass::{Docs as Documentation, Integration, Ordinary, Unknown};
    let cases: [(_, &[_], _); 9] = [
        (Ordinary, &[Source], 1),
        (Documentation, &[Docs, Admission], 2),
        (Documentation, &[Docs], 1),
        (Ordinary, &[MovedGate], 2),
        (Ordinary, &[DeletedGate], 2),
        (Unknown, &[Source], 2),
        (Integration, &[Source], 2),
        (Ordinary, &[WeakenedGuard], 2),
        (Documentation, &[EmbeddedSkill], 2),
    ];
    for (class, changes, required) in cases {
        let mut model = campaign();
        install(&mut model, batch(1, vec![input(1, 11, None)]));
        let picked = model.freeze(1, 1).unwrap();
        let beta = candidate(&model, 1, 10, 300, picked);
        bind(&mut model, &beta, vec![scope(1, class, changes)]);
        let binding = beta.binding;
        let mut text_only = vote(&model, binding, 1, 1, 5);
        text_only.witnessed = false;
        assert_eq!(model.record_vote(text_only), Err(Refusal::Witness));
        gate(&mut model, &beta);
        for seat in [1, 2] {
            model
                .record_vote(vote(&model, binding, 1, 1, seat))
                .unwrap();
        }
        assert_eq!(
            model.reuse_report(binding).unwrap()[0].missing,
            required - 1
        );
        if required == 2 {
            assert_eq!(model.push(binding), Err(Refusal::Coverage));
        }
        model.record_vote(vote(&model, binding, 1, 2, 3)).unwrap();
        model.push(binding).unwrap();
        let evidence = green(&mut model, &beta, 8);
        if required == 2 {
            let missing = Evidence {
                delta_seat: 9,
                ..evidence
            };
            assert_eq!(model.publish_go(missing), Err(Refusal::DeltaMissing));
        }
        model.publish_go(evidence).unwrap();
    }
    let mut model = campaign();
    install(&mut model, batch(1, vec![input(1, 11, None)]));
    let picked = model.freeze(1, 1).unwrap();
    let beta = candidate(&model, 1, 10, 300, picked);
    bind(
        &mut model,
        &beta,
        vec![
            scope(1, PathClass::Gate, &[Change::Source]),
            scope(2, PathClass::Gate, &[Change::Source]),
        ],
    );
    for family in [1, 2] {
        model
            .record_vote(vote(&model, beta.binding, family, family, family))
            .unwrap();
    }
    assert!(model
        .reuse_report(beta.binding)
        .unwrap()
        .iter()
        .all(|r| r.missing == 1));
}

#[test]
fn tier_audit_arrival_order() {
    let mut model = campaign();
    let (beta, assignments) = setup(&mut model, 1, 300, false);
    assert!((30..=48).contains(&assignments.len()));
    assert_eq!(model.audit_rate(PathClass::Ordinary).unwrap(), 10);
    let mut replay = model.clone();
    replay.restart().unwrap();
    assert_eq!(
        replay
            .sample_audits(beta.binding, 1, &[Family(4), Family(3)])
            .unwrap(),
        assignments
    );
    let mut clean = model.clone();
    for assignment in assignments.iter().take(30) {
        clean
            .observe_audit(receipt(*assignment, Verdict::Pass, false, 2))
            .unwrap();
    }
    assert_eq!(clean.audit_rate(PathClass::Ordinary).unwrap(), 5);
    cover(&mut model, &beta);

    for when in 0..3 {
        let mut model = model.clone();
        let binding = beta.binding;
        let negative = receipt(assignments[0], Verdict::RequestChanges, true, 3);
        let mut go = None;
        if when > 0 {
            model.push(binding).unwrap();
            let evidence = green(&mut model, &beta, 2);
            model.publish_go(evidence).unwrap();
            go = Some(evidence);
        }
        if when == 2 {
            model.land(binding).unwrap();
        }
        let result = model.observe_audit(negative).unwrap();
        assert_eq!(model.escalations().unwrap(), 1);
        assert_eq!(model.reuse_report(binding).unwrap()[0].missing, 1);
        match when {
            0 => assert_eq!(model.push(binding), Err(Refusal::AuditBlocked)),
            1 => {
                assert_eq!(model.publish_go(go.unwrap()), Err(Refusal::AuditBlocked));
                assert_eq!(model.land(binding), Err(Refusal::AuditBlocked));
            }
            _ => assert_eq!(
                model.audit_repairs().unwrap(),
                [(binding, assignments[0].scope)].into()
            ),
        }
        assert_eq!(model.observe_audit(negative), Ok(result));
        assert_eq!(model.escalations().unwrap(), 1);
        if when == 1 {
            let mut reverted = model.clone();
            let decision = Disposition::Revert(BatchId(1));
            for _ in 0..2 {
                reverted
                    .dispose_audit(assignments[0].id, binding, decision)
                    .unwrap();
            }
            assert!(reverted.is_reopened(BatchId(1)).unwrap());
        }
        if when < 2 {
            for _ in 0..2 {
                model
                    .dispose_audit(assignments[0].id, binding, Disposition::Dismissed)
                    .unwrap();
            }
            if when == 0 {
                assert_eq!(model.push(binding), Err(Refusal::Coverage));
                let mut revised = model.clone();
                revised
                    .set_review_policy(
                        2,
                        Reviewers {
                            writers: [Family(9)].into(),
                            excluded: [Family(1)].into(),
                        },
                    )
                    .unwrap();
                assert_eq!(revised.reuse_report(binding).unwrap()[0].missing, 2);
                assert_eq!(revised.push(binding), Err(Refusal::Manifest));
            } else {
                assert_eq!(model.publish_go(go.unwrap()), Err(Refusal::Coverage));
                assert_eq!(model.land(binding), Err(Refusal::Coverage));
            }
            for row in model.reuse_report(binding).unwrap() {
                if row.missing != 0 {
                    model
                        .record_vote(vote(&model, binding, row.scope.0, 2, row.scope.0))
                        .unwrap();
                }
            }
            let evidence = if let Some(evidence) = go {
                evidence
            } else {
                model.push(binding).unwrap();
                green(&mut model, &beta, 2)
            };
            model.publish_go(evidence).unwrap();
            model.land(binding).unwrap();
        }
        assert_eq!(model.policy_revision().unwrap(), 1);
    }
}

#[test]
fn audit_escalates_at_maximum_policy_revision() {
    let mut model = campaign();
    model
        .set_review_policy(
            u64::MAX,
            Reviewers {
                writers: [Family(9)].into(),
                excluded: [Family(8)].into(),
            },
        )
        .unwrap();
    let (beta, assigned) = setup(&mut model, 1, 300, false);
    cover(&mut model, &beta);
    let negative = receipt(assigned[0], Verdict::RequestChanges, true, 3);
    let effect = model.observe_audit(negative).unwrap();
    assert!(effect.escalated);
    assert_eq!(model.observe_audit(negative), Ok(effect));
    assert_eq!(model.policy_revision().unwrap(), u64::MAX);
    assert_eq!(model.reuse_report(beta.binding).unwrap()[0].missing, 1);
    assert_eq!(model.push(beta.binding), Err(Refusal::AuditBlocked));
}

#[test]
fn audit_of_inherited_scope_survives_replacement() {
    let mut model = campaign();
    let (_, assignments) = setup(&mut model, 1, 300, false);
    let sample = assignments[0];
    model.abandon(1).unwrap();
    let (mut changed, mut clean) = (model.clone(), model.clone());
    let (b, _) = setup(&mut model, 2, 400, false);
    let links = model.audit_links(b.binding).unwrap();
    assert_eq!(links[&sample.id], sample.version);
    cover(&mut model, &b);
    model.push(b.binding).unwrap();
    let good = green(&mut model, &b, 2);
    model.publish_go(good).unwrap();
    let mut landed = model.clone();
    landed.land(b.binding).unwrap();
    let negative = receipt(sample, Verdict::RequestChanges, true, 4);
    let effect = model.observe_audit(negative).unwrap();
    assert_eq!(model.land(b.binding), Err(Refusal::AuditBlocked));
    model.restart().unwrap();
    assert_eq!(model.observe_audit(negative), Ok(effect));
    let effect = landed.observe_audit(negative).unwrap();
    assert_eq!(
        landed.audit_repairs().unwrap(),
        [(b.binding, sample.scope)].into()
    );
    landed.restart().unwrap();
    assert_eq!(landed.observe_audit(negative), Ok(effect));
    assert_eq!(landed.audit_repairs().unwrap().len(), 1);
    assert_eq!(landed.escalations().unwrap(), 1);

    let (incompatible, _) = setup(&mut changed, 2, 400, true);
    let links = changed.audit_links(incompatible.binding).unwrap();
    assert!(!links.contains_key(&sample.id));
    cover(&mut changed, &incompatible);
    changed.push(incompatible.binding).unwrap();
    let green = green(&mut changed, &incompatible, 2);
    changed.publish_go(green).unwrap();
    changed.land(incompatible.binding).unwrap();
    changed.observe_audit(negative).unwrap();
    assert!(changed.audit_repairs().unwrap().is_empty());
    assert_eq!(changed.escalations().unwrap(), 1);

    // An orphaned negative keeps its scope history for a later compatible candidate.
    let unlinked = receipt(sample, Verdict::RequestChanges, false, 4);
    clean.observe_audit(unlinked).unwrap();
    let (later, _) = setup(&mut clean, 2, 500, false);
    cover(&mut clean, &later);
    assert_eq!(clean.push(later.binding), Err(Refusal::AuditBlocked));
}

#[test]
fn late_audit_pass_is_clean_once() {
    let mut model = campaign();
    let (_, assignments) = setup(&mut model, 1, 300, false);
    let sample = assignments[0];
    model.abandon(1).unwrap();
    let (b, _) = setup(&mut model, 2, 400, false);
    cover(&mut model, &b);
    model.push(b.binding).unwrap();
    let evidence = green(&mut model, &b, 2);
    model.publish_go(evidence).unwrap();
    model.land(b.binding).unwrap();

    let current = model
        .reseat_audit(sample.id, sample.version, Family(5), 3)
        .unwrap();
    assert_eq!(
        model.landed_audits(b.binding).unwrap()[&sample.id],
        sample.version
    );
    assert_eq!(
        model.observe_audit(receipt(sample, Verdict::Pass, false, 4)),
        Err(Refusal::Slot)
    );
    let passed = receipt(current, Verdict::Pass, false, 4);
    let outcome = model.observe_audit(passed).unwrap();
    assert_eq!(outcome.linked_landed, [b.binding].into());
    model.restart().unwrap();
    assert_eq!(model.observe_audit(passed), Ok(outcome));
    assert_eq!(model.clean_audits(PathClass::Ordinary).unwrap(), 1);
    assert!(model.audit_repairs().unwrap().is_empty());
    assert_eq!(model.escalations().unwrap(), 0);
    assert_eq!(model.policy_revision().unwrap(), 1);
}

#[test]
fn audit_quota_deferral_is_finite() {
    let mut model = campaign();
    let (_, assigned) = setup(&mut model, 1, 300, false);
    let (c, b) = (assigned[0], assigned[1]);
    for (from, to, kind) in [(10, 22, WaitKind::Quota), (30, 42, WaitKind::Capacity)] {
        model.defer_audit(c.id, Wait { from, to, kind }).unwrap();
    }
    let over = Wait {
        from: 43,
        to: 44,
        kind: WaitKind::Quota,
    };
    assert_eq!(model.defer_audit(c.id, over), Err(Refusal::Quota));
    let family = Family(5);
    let new = model.reseat_audit(c.id, c.version, family, 44).unwrap();
    let late = receipt(b, Verdict::Pass, false, 50);
    assert_eq!(model.observe_audit(late), Err(Refusal::Quota));
    assert!(model.expire_audits(50).unwrap().contains(&b.id));
    let newest = model.reseat_audit(c.id, new.version, c.family, 65).unwrap();
    assert_eq!(
        model.reseat_audit(c.id, newest.version, family, 66),
        Err(Refusal::Quota)
    );
    assert_eq!(
        model.observe_audit(receipt(c, Verdict::Pass, false, 70)),
        Err(Refusal::Slot)
    );
    assert!(model
        .observe_audit(receipt(newest, Verdict::Pass, false, 73))
        .is_ok());
}

#[test]
fn reseat_fences_displaced_vote() {
    let mut model = campaign();
    install(&mut model, batch(1, vec![input(1, 11, None)]));
    let picked = model.freeze(1, 1).unwrap();
    let beta = candidate(&model, 1, 10, 300, picked);
    let binding = beta.binding;
    bind(
        &mut model,
        &beta,
        vec![scope(1, PathClass::Gate, &[Change::Source])],
    );
    let displaced = vote(&model, binding, 1, 2, 2);
    model.record_vote(vote(&model, binding, 1, 1, 1)).unwrap();
    model
        .assign_review(binding, ScopeId(1), SeatId(2), Family(2))
        .unwrap();
    let quota = QuotaWait {
        binding,
        scope: ScopeId(1),
        seat: SeatId(2),
        version: 1,
        now: 1,
        resets: vec![12, 8, 16],
    };
    assert_eq!(model.review_quota(quota.clone()), Err(Refusal::Quota));
    model.deploy(Milestone::G2b).unwrap();
    model.deploy(Milestone::U3).unwrap();
    assert_eq!(model.review_quota(quota.clone()), Ok(8));
    assert_eq!(model.review_quota(quota), Ok(8));
    assert!(model.wake_quota(7).unwrap().is_empty());
    assert_eq!(model.wake_quota(8).unwrap(), [SeatId(2)]);
    assert!(model.wake_quota(16).unwrap().is_empty());
    for invalid in [Family(1), Family(9), Family(8)] {
        assert_eq!(
            model.reseat_review(SeatId(2), 1, invalid),
            Err(Refusal::Slot)
        );
    }
    assert_eq!(model.reseat_review(SeatId(2), 1, Family(3)), Ok(2));
    model.restart().unwrap();
    assert_eq!(model.record_vote(displaced), Err(Refusal::Slot));
    let mut replacement = vote(&model, binding, 1, 3, 2);
    replacement.version = 2;
    model.record_vote(replacement).unwrap();
    assert_eq!(
        model.reuse_report(binding).unwrap()[0].current,
        [Family(1), Family(3)].into()
    );
}
