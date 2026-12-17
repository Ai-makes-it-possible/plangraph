use pg_train_model::*;

#[path = "protocol.rs"]
#[allow(dead_code)]
mod support;
use support::*;

fn cut(model: &mut Model, beta: &Candidate) {
    manifest(model, beta);
    gate(model, beta);
    model.push(beta.binding).unwrap();
}

fn diagnose_parent(model: &mut Model, suite: SuiteReceipt) {
    let parent = BatchId(1);
    model
        .record_diagnosis(Diagnosis {
            suite,
            tested: vec![parent],
            culprit: parent,
        })
        .unwrap();
}

fn land_exact(
    model: &mut Model,
    train: u64,
    base: u64,
    head: u64,
    expected: &[PartHead],
) -> Binding {
    let parts = model.freeze(train, expected.len()).unwrap();
    assert_eq!(parts, expected);
    let beta = candidate(model, train, base, head, parts);
    cut(model, &beta);
    let evidence = green(model, &beta, train + 99);
    model.publish_go(evidence).unwrap();
    model.land(beta.binding).unwrap();
    model.observe_main(main_run(train + 20, head));
    beta.binding
}

#[test]
fn held_descendant_rebinds_after_parent_lands() {
    let mut model = campaign();
    let p = input(1, 31, None);
    let child = input(2, 32, Some(p.head));
    let x = input(3, 33, None);
    for (id, item) in [(1, p), (2, child), (3, x)] {
        install(&mut model, batch(id, vec![item]));
    }
    let selected = model.freeze(1, 3).unwrap();
    let beta = candidate(&model, 1, 10, 300, selected);
    cut(&mut model, &beta);
    let red = take_suite(&mut model, beta.binding, 1, SuiteVerdict::Red);
    diagnose_parent(&mut model, red);
    let recovery = model.recover_red(red, Some(BatchId(1))).unwrap();
    assert_eq!(
        recovery,
        Recovery::Dropped {
            batch: BatchId(1),
            held: vec![BatchId(2)],
            strikes: 1
        }
    );
    model.restart().unwrap();

    let updated = input(1, 51, None);
    let new_child = input(2, 52, Some(updated.head));
    let released = Rebind {
        drop: DropEvent::Ci(red),
        replacement: batch(2, vec![new_child]),
    };
    let held = Some((DropEvent::Ci(red), vec![child]));
    assert_eq!(model.held(BatchId(2)).unwrap(), held);
    assert_eq!(model.admit(batch(2, vec![new_child])), Err(Refusal::Intake));
    model
        .readmit(DropEvent::Ci(red), batch(1, vec![updated]))
        .unwrap();
    assert_eq!(model.rebind(released.clone()), Err(Refusal::Rebind));
    land_exact(&mut model, 2, 10, 400, &[x.head]);
    land_exact(&mut model, 3, 400, 500, &[updated.head]);

    let old_parent = input(2, 52, Some(p.head));
    assert_eq!(
        model.rebind(Rebind {
            drop: DropEvent::Ci(red),
            replacement: batch(2, vec![old_parent])
        }),
        Err(Refusal::Rebind)
    );
    let old_evidence = Intake {
        parts: vec![new_child],
        ..batch(2, vec![child])
    };
    assert_eq!(
        model.rebind(Rebind {
            drop: DropEvent::Ci(red),
            replacement: old_evidence
        }),
        Err(Refusal::Intake)
    );
    model.rebind(released.clone()).unwrap();
    model.restart().unwrap();
    model.rebind(released).unwrap();
    assert_eq!(model.pending_batches().unwrap(), [BatchId(2)]);
    assert_eq!(model.freeze(4, 2).unwrap(), [new_child.head]);
    assert_eq!(model.held(BatchId(2)).unwrap(), None);
}

#[test]
fn alpha_retry_replay_after_catchup() {
    let mut model = campaign();
    active_repair(&mut model);
    let p = input(1, 31, None);
    let c = input(2, 32, Some(p.head));
    let g = input(3, 33, Some(c.head));
    let x = input(4, 34, None);
    for (id, item) in [(1, p), (2, c), (3, g), (4, x)] {
        install(&mut model, batch(id, vec![item]));
    }
    let picked = model.freeze(1, 4).unwrap();
    let beta = candidate(&model, 1, 10, 300, picked);
    cut(&mut model, &beta);
    let stale = take_suite(&mut model, beta.binding, 1, SuiteVerdict::Red);
    let red = take_suite(&mut model, beta.binding, 2, SuiteVerdict::Red);
    assert_eq!(model.recover_red(stale, None), Err(Refusal::AttemptStale));
    let child = BatchId(2);
    let open = Diagnosis {
        suite: red,
        tested: vec![child],
        culprit: child,
    };
    assert_eq!(model.record_diagnosis(open), Err(Refusal::Recovery));
    let culprit = Some(BatchId(1));
    assert_eq!(model.recover_red(red, culprit), Err(Refusal::Recovery));
    diagnose_parent(&mut model, red);
    let outcome = model.recover_red(red, Some(BatchId(1))).unwrap();
    assert_eq!(
        outcome,
        Recovery::Dropped {
            batch: BatchId(1),
            held: vec![BatchId(2), BatchId(3)],
            strikes: 1
        }
    );
    let pin = model.pin().unwrap();
    model.merge_repair(repair(pin)).unwrap();
    catch_up(&mut model, pin, 11, 102);
    publish(&mut model, 100);
    model.restart().unwrap();
    assert_eq!(model.recover_red(red, culprit).unwrap(), outcome);
    let attempt = Attempt { run: 3, number: 1 };
    let callback = model.observe_attempt(beta.binding, attempt);
    assert_eq!(callback, Err(Refusal::TrainMissing));
    assert_eq!(model.land(beta.binding), Err(Refusal::TrainMissing));
    let late = Evidence {
        replay: beta.binding,
        suite: red,
        delta_seat: 1,
    };
    assert_eq!(model.publish_go(late), Err(Refusal::TrainMissing));
    model.observe_main(main_run(3, 11));
    let new_p = input(1, 41, None);
    let new_c = input(2, 42, Some(new_p.head));
    let new_g = input(3, 43, Some(new_c.head));
    let retry = batch(1, vec![new_p]);
    model.readmit(DropEvent::Ci(red), retry.clone()).unwrap();
    model.readmit(DropEvent::Ci(red), retry).unwrap();
    assert_eq!(model.pending_batches().unwrap(), [BatchId(4), BatchId(1)]);
    let g_rebind = Rebind {
        drop: DropEvent::Ci(red),
        replacement: batch(3, vec![new_g]),
    };
    assert_eq!(model.rebind(g_rebind.clone()), Err(Refusal::Rebind));
    let landed = land_exact(&mut model, 2, 11, 400, &[x.head]);
    assert_eq!(model.land(landed), Err(Refusal::TrainMissing));
    land_exact(&mut model, 3, 400, 500, &[new_p.head]);
    model
        .rebind(Rebind {
            drop: DropEvent::Ci(red),
            replacement: batch(2, vec![new_c]),
        })
        .unwrap();
    assert_eq!(model.rebind(g_rebind.clone()), Err(Refusal::Rebind));
    land_exact(&mut model, 4, 500, 600, &[new_c.head]);
    model.rebind(g_rebind).unwrap();
    assert_eq!(model.freeze(5, 1).unwrap(), [new_g.head]);
}

#[test]
fn balanced_bisection_and_single_stack_prefix_require_fresh_ci() {
    for (parents, counts) in [
        (
            vec![None, Some(part(1, 31)), None, Some(part(3, 33)), None],
            (2, 3),
        ),
        (vec![None, Some(part(1, 31)), Some(part(2, 32))], (1, 2)),
    ] {
        let mut model = campaign();
        for (i, parent) in parents.into_iter().enumerate() {
            let id = i as u64 + 1;
            install(&mut model, batch(id, vec![input(id, 30 + id, parent)]));
        }
        let picked = model.freeze(1, 9).unwrap();
        let beta = candidate(&model, 1, 10, 300, picked.clone());
        cut(&mut model, &beta);
        let red = take_suite(&mut model, beta.binding, 1, SuiteVerdict::Red);
        let Recovery::Bisect { first, second } = model.recover_red(red, None).unwrap() else {
            panic!("expected two retry selections");
        };
        assert_eq!((first.len(), second.len()), counts);
        let first_heads = &picked[..counts.0];
        let second_heads = &picked[counts.0..];
        land_exact(&mut model, 2, 10, 400, first_heads);
        assert_eq!(model.freeze(3, 9).unwrap(), second_heads);
        let rest = candidate(&model, 3, 400, 500, second_heads.to_vec());
        cut(&mut model, &rest);
        assert_eq!(
            model.record_suite(SuiteReceipt {
                verdict: SuiteVerdict::FullGreen,
                ..red
            }),
            Err(Refusal::TrainMismatch)
        );
    }
}

#[test]
fn campaign_cut_requires_current_gate_proof() {
    let mut model = campaign();
    install(&mut model, batch(1, vec![input(1, 11, None)]));
    let picked = model.freeze(1, 1).unwrap();
    let beta = candidate(&model, 1, 10, 300, picked);
    manifest(&mut model, &beta);
    let good = GateProof {
        binding: beta.binding,
        policy: 1,
        exit: 0,
        status_head: beta.binding.head,
        status: GateStatus::Success,
    };
    for proof in [
        None,
        Some(GateProof { exit: 1, ..good }),
        Some(GateProof {
            status_head: 301,
            ..good
        }),
        Some(GateProof {
            status: GateStatus::Missing,
            ..good
        }),
    ] {
        if let Some(proof) = proof {
            model.observe_gate(proof).unwrap();
        }
        assert_eq!(model.push(beta.binding), Err(Refusal::Gate));
    }
    gate(&mut model, &beta);
    model.push(beta.binding).unwrap();
    model
        .observe_gate(GateProof {
            status: GateStatus::Failure,
            ..good
        })
        .unwrap();
    let evidence = green(&mut model, &beta, 1);
    assert_eq!(model.publish_go(evidence), Err(Refusal::Gate));
}

#[test]
fn tranche_rebind_and_retry() {
    let mut model = campaign();
    let intake = batch(1, vec![input(1, 11, None)]);
    model.inventory(intake.clone()).unwrap();
    assert_eq!(model.freeze(1, 1), Err(Refusal::NoEligibleParts));
    model.admit(intake).unwrap();
    install(&mut model, batch(2, vec![input(2, 12, None)]));
    let picked = model.freeze(1, 2).unwrap();
    let beta = candidate(&model, 1, 10, 300, picked);
    cut(&mut model, &beta);
    let red = take_suite(&mut model, beta.binding, 1, SuiteVerdict::Red);
    diagnose_parent(&mut model, red);
    model.recover_red(red, Some(BatchId(1))).unwrap();
    assert!(model.is_reopened(BatchId(1)).unwrap());
    let picked = model.freeze(2, 1).unwrap();
    assert_eq!(picked, [part(2, 12)]);
    let retry = candidate(&model, 2, 10, 400, picked);
    assert_eq!(model.push(retry.binding), Err(Refusal::Manifest));
    manifest(&mut model, &retry);
    assert_eq!(model.push(retry.binding), Err(Refusal::Gate));
    gate(&mut model, &retry);
    model.push(retry.binding).unwrap();
    let binding = retry.binding;
    let rebound = model.observe_attempt(binding, red.attempt);
    assert_eq!(rebound, Err(Refusal::ReplayUnbound));
    let diagnostic = SuiteReceipt {
        binding,
        verdict: SuiteVerdict::DiagnosticGreen,
        ..red
    };
    let refused = model.record_suite(diagnostic);
    assert_eq!(refused, Err(Refusal::Suite(SuiteVerdict::DiagnosticGreen)));
    let evidence = green(&mut model, &retry, 2);
    let stale = Evidence {
        suite: red,
        ..evidence
    };
    assert_eq!(model.publish_go(stale), Err(Refusal::SuiteUnbound));
    model.publish_go(evidence).unwrap();
    assert_eq!(model.land(retry.binding), Ok(vec![part(2, 12)]));
}

#[test]
fn catchup_preserves_both_sides() {
    let mut model = campaign();
    active_repair(&mut model);
    let old = model.pin().unwrap();
    install(&mut model, batch(1, vec![input(1, 31, None)]));
    let picked = model.freeze(1, 1).unwrap();
    let stale = candidate(&model, 1, 10, 300, picked);
    manifest(&mut model, &stale);
    gate(&mut model, &stale);
    model.move_pin(old, 101).unwrap();
    let pin = model.pin().unwrap();
    let delivery = Publication { pin, expected: 100 };
    let failed = PushOutcome::TrailerRefusal;
    model.publish_pin(delivery, failed).unwrap();
    assert!(model.publication_pending().unwrap());
    assert_eq!(model.publication_history().unwrap(), &[(delivery, failed)]);
    assert_eq!(model.push(stale.binding), Err(Refusal::Manifest));
    model.merge_repair(repair(pin)).unwrap();

    let conflict = |pin| CatchUp {
        pin,
        repaired_main: 11,
    };
    let wrong_ref = Pin {
        name: PinRef(9),
        ..pin
    };
    for wrong in [old, wrong_ref] {
        assert_eq!(
            model.catch_up(conflict(wrong), Reconciliation::Conflict),
            Err(Refusal::Pin)
        );
    }
    let event = conflict(pin);
    model.catch_up(event, Reconciliation::Conflict).unwrap();
    assert_eq!(model.conflict().unwrap(), Some(event));
    assert_eq!(model.pin(), Ok(pin));

    let mut second = RepairRequest {
        pr: 2,
        main: 11,
        result: 12,
        ..repair(pin)
    };
    second.checks = RepairChecks::Full {
        pr: second.pr,
        head: second.head,
    };
    for review in &mut second.reviews {
        review.pr = second.pr;
    }
    assert_eq!(
        model.merge_repair(second.clone()),
        Err(Refusal::CatchUpPending)
    );
    let missing = Reconciliation::Merged {
        tip: 102,
        retained: [11].into(),
    };
    assert_eq!(model.catch_up(event, missing), Err(Refusal::CatchUpProof));
    catch_up(&mut model, pin, 11, 102);
    assert_eq!(model.conflict().unwrap(), None);
    second.pin = model.pin().unwrap();
    let current = second.pin;
    model.merge_repair(second).unwrap();
    catch_up(&mut model, current, 12, 103);
    assert_eq!(
        model.publish_pin(delivery, PushOutcome::Published),
        Err(Refusal::Pin)
    );
    assert!(model.publication_pending().unwrap());
    publish(&mut model, 100);
    assert!(!model.publication_pending().unwrap());
    model.observe_main(main_run(2, 12));
    assert_eq!(model.push(stale.binding), Err(Refusal::StaleBase));
    model.restart().unwrap();
    assert_eq!(model.push(stale.binding), Err(Refusal::TrainMissing));
    let picked = model.freeze(2, 1).unwrap();
    let current = candidate(&model, 2, 12, 301, picked);
    assert_eq!(model.push(current.binding), Err(Refusal::Manifest));
    manifest(&mut model, &current);
    assert_eq!(model.push(current.binding), Err(Refusal::Gate));
    gate(&mut model, &current);
    model.push(current.binding).unwrap();
}
