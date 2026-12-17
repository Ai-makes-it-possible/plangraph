use pg_train_model::*;
#[path = "protocol.rs"]
#[allow(dead_code)]
mod support;
use support::*;

fn scope(id: u64) -> ScopeInput {
    support::scope(
        id,
        if id == 9 {
            PathClass::Integration
        } else {
            PathClass::Ordinary
        },
    )
}

fn build(
    model: &mut Model,
    train: u64,
    base: u64,
    head: u64,
    scopes: Vec<ScopeInput>,
) -> ManifestInput {
    let selected = model.freeze(train, 9).unwrap();
    manifest_input(candidate(model, train, base, head, selected), scopes)
}

#[test]
fn compatible_vote_reuse() {
    let mut model = campaign();
    let old = batch(1, vec![input(1, 11, None)]);
    model.inventory(old.clone()).unwrap();
    model.seal_inventory().unwrap();
    let newer = batch(1, vec![input(1, 12, None)]);
    assert_eq!(
        model.admit(Intake {
            proof: IntakeProof::Historical,
            ..newer
        }),
        Err(Refusal::Intake)
    );
    model
        .admit(Intake {
            proof: IntakeProof::Historical,
            ..old
        })
        .unwrap();
    let mut a = build(
        &mut model,
        1,
        10,
        300,
        vec![scope(1), scope(2), scope(3), scope(9)],
    );
    a.scopes[1].changes.insert(Change::Admission);
    let first = a.candidate.binding;
    model.bind_manifest(a.clone()).unwrap();
    for id in [1, 2, 3, 9] {
        model.record_vote(vote(&model, first, id, 1, id)).unwrap();
    }
    let report = model.reuse_report(first).unwrap();
    assert_eq!(report[1].gap, Some(Gap::StrictCoverage));
    assert_eq!(report[1].missing, 1);
    model.record_vote(vote(&model, first, 2, 2, 100)).unwrap();
    model.record_vote(vote(&model, first, 9, 2, 101)).unwrap();
    assert!(model
        .reuse_report(first)
        .unwrap()
        .iter()
        .all(|r| r.missing == 0));
    model.abandon(1).unwrap();

    // Base-only change and integration rebuild after merging main.
    model.advance_main(10, 20).unwrap();
    model.observe_main(main_run(2, 20));
    let mut b = build(&mut model, 2, 20, 400, a.scopes.clone());
    b.classified.insert(TargetPath {
        target: 44,
        path: 44,
        kind: TargetKind::ConfigKey,
    });
    let second = b.candidate.binding;
    model.bind_manifest(b.clone()).unwrap();
    let report = model.reuse_report(second).unwrap();
    assert_eq!(report[0].reused, [Family(1)].into());
    assert_eq!(report[1].reused, [Family(1), Family(2)].into());
    assert_eq!(report[2].missing, 0);
    assert_eq!(report[3].gap, Some(Gap::FreshIntegration));
    model.record_vote(vote(&model, second, 9, 1, 200)).unwrap();
    model.record_vote(vote(&model, second, 9, 2, 201)).unwrap();
    assert!(model
        .reuse_report(second)
        .unwrap()
        .iter()
        .all(|r| r.missing == 0));
    model.abandon(2).unwrap();

    model
        .set_review_policy(
            2,
            Reviewers {
                writers: [Family(9)].into(),
                excluded: [Family(2)].into(),
            },
        )
        .unwrap();
    let mut c = build(&mut model, 3, 20, 500, b.scopes);
    c.blobs[2].dependencies.insert(99, Some(2));
    c.scopes[0].criteria = Some(2);
    let third = c.candidate.binding;
    model.bind_manifest(c).unwrap();
    let report = model.reuse_report(third).unwrap();
    assert_eq!(report[0].gap, Some(Gap::ChangedScope));
    assert_eq!(report[1].reused, [Family(1)].into());
    assert_eq!(report[1].gap, Some(Gap::FamilyExcluded));
    assert_eq!(report[2].gap, Some(Gap::ChangedScope));
    assert_eq!(report[3].gap, Some(Gap::FreshIntegration));
    model.record_vote(vote(&model, third, 2, 3, 300)).unwrap();
    assert_eq!(model.reuse_report(third).unwrap()[1].missing, 0);
}

fn missing_seats(model: &Model, binding: Binding) -> Vec<usize> {
    model
        .reuse_report(binding)
        .unwrap()
        .iter()
        .map(|row| row.missing)
        .collect()
}

#[test]
fn large_range_dependency_evidence_survives_growth() {
    let mut model = campaign();
    install(&mut model, batch(1, vec![input(1, 11, None)]));
    let mut a = build(&mut model, 1, 10, 300, vec![scope(1), scope(2), scope(9)]);
    let kinds = [
        TargetKind::AddedDeclaration,
        TargetKind::DeletedDeclaration,
        TargetKind::CommandArm,
        TargetKind::ConfigKey,
        TargetKind::SchemaPath,
    ];
    a.classified = (1..=156)
        .map(|target| TargetPath {
            target,
            path: 1000 + target,
            kind: kinds[target as usize % kinds.len()],
        })
        .collect();
    assert_eq!(a.classified.len(), 156);
    a.scopes[0].targets = (1..=155).collect();
    a.scopes[1].targets = [156].into();
    a.blobs = (1..=156)
        .map(|target| TargetBlobs {
            target,
            definition: Some(target * 10),
            dependencies: [(301, Some(711)), (302, Some(712)), (303, Some(713))].into(),
        })
        .collect();
    let first = a.candidate.binding;
    model.bind_manifest(a.clone()).unwrap();
    for id in [1, 2] {
        model.record_vote(vote(&model, first, id, 1, id)).unwrap();
    }
    model.abandon(1).unwrap();

    a.candidate = build(&mut model, 2, 10, 400, vec![]).candidate;
    a.classified.insert(TargetPath {
        target: 157,
        path: 1157,
        kind: TargetKind::ConfigKey,
    });
    let second = a.candidate.binding;
    model.bind_manifest(a.clone()).unwrap();
    for id in [1, 2] {
        let prior = &model.scope_evidence(first, ScopeId(id)).unwrap().dependency;
        let current = &model
            .scope_evidence(second, ScopeId(id))
            .unwrap()
            .dependency;
        assert!(prior.is_some());
        assert_eq!(prior, current);
    }
    assert_eq!(missing_seats(&model, second), [0, 0, 2]);
    model.abandon(2).unwrap();

    a.candidate = build(&mut model, 3, 10, 500, vec![]).candidate;
    a.blobs[0].dependencies.insert(301, Some(999));
    let third = a.candidate.binding;
    model.bind_manifest(a.clone()).unwrap();
    assert_eq!(missing_seats(&model, third), [1, 0, 2]);
    model.abandon(3).unwrap();

    for train in 4..=5 {
        a.candidate = build(&mut model, train, 10, 600 + train, vec![]).candidate;
        a.scopes[0].targets.clear();
        a.blobs[155].definition = None;
        let binding = a.candidate.binding;
        model.bind_manifest(a.clone()).unwrap();
        for id in [1, 2] {
            assert_eq!(
                model
                    .scope_evidence(binding, ScopeId(id))
                    .unwrap()
                    .dependency,
                None
            );
            assert_eq!(
                model.record_vote(vote(&model, binding, id, 1, 900 + id)),
                Err(Refusal::Witness)
            );
        }
        assert!(model
            .reuse_report(binding)
            .unwrap()
            .iter()
            .take(2)
            .all(|r| r.gap == Some(Gap::MissingEvidence)));
        model.abandon(train).unwrap();
    }
}

#[test]
fn candidate_reuse_report_is_exhaustive() {
    let mut model = campaign();
    install(&mut model, batch(1, vec![input(1, 11, None)]));
    let a = build(&mut model, 1, 10, 300, vec![scope(1), scope(2), scope(9)]);
    let first = a.candidate.binding;
    model.bind_manifest(a.clone()).unwrap();
    model.record_vote(vote(&model, first, 1, 1, 1)).unwrap();
    model.abandon(1).unwrap();
    let mut b = build(&mut model, 2, 10, 400, a.scopes);
    b.scopes[1].id = ScopeId(3);
    let second = b.candidate.binding;
    model.bind_manifest(b).unwrap();
    let report = model.reuse_report(second).unwrap();
    assert_eq!(report.len(), 3);
    assert_eq!(report[0].reused, [Family(1)].into());
    assert_eq!(report[0].gap, None);
    assert_eq!(report[1].gap, Some(Gap::NoReceipt));
    assert_eq!(report[2].gap, Some(Gap::FreshIntegration));
    assert!(report
        .iter()
        .all(|row| (row.missing == 0) == row.gap.is_none()));
}

fn enable_import(model: &mut Model) {
    for milestone in IMPORT_MILESTONES {
        model.deploy(milestone).unwrap();
    }
}

#[test]
fn import_replay() {
    let mut model = campaign();
    install(&mut model, batch(1, vec![input(1, 11, None)]));
    let a = build(&mut model, 1, 10, 300, vec![scope(1), scope(9)]);
    let beta = a.candidate.clone();
    let binding = beta.binding;
    model.bind_manifest(a).unwrap();
    gate(&mut model, &beta);
    let good = vote(&model, binding, 1, 1, 1);
    let row = |id, vote| ImportRow {
        id,
        expected: binding,
        vote,
    };
    let before = format!("{model:?}");
    assert_eq!(model.scan_import(&[row(1, good.clone())]), [1]);
    assert_eq!(format!("{model:?}"), before);
    assert_eq!(
        model.import_vote(binding, row(1, good.clone())),
        Err(Refusal::ImportUnavailable)
    );
    enable_import(&mut model);
    let mut forged = good.clone();
    forged.serving = Family(6);
    let mut stale = good.clone();
    stale.origin.head += 1;
    let mut regrouped = good.clone();
    regrouped.scope = ScopeId(20);
    let mut missing_patch = good.clone();
    missing_patch.evidence.hunks.clear();
    let mut missing_criteria = good.clone();
    missing_criteria.evidence.criteria = None;
    for (id, invalid, reason) in [
        (2, forged, ImportGap::Witness),
        (3, stale, ImportGap::Stale),
        (4, regrouped, ImportGap::Scope),
        (5, missing_patch, ImportGap::Missing),
        (6, missing_criteria, ImportGap::Missing),
    ] {
        assert_eq!(
            model.import_vote(binding, row(id, invalid)),
            Ok(ImportOutcome::Held(reason))
        );
    }
    assert_eq!(
        model.import_vote(binding, row(1, good.clone())),
        Ok(ImportOutcome::Credited)
    );
    assert_eq!(
        model.import_vote(binding, row(7, good.clone())),
        Ok(ImportOutcome::Held(ImportGap::Duplicate))
    );
    let mut conflicting = good.clone();
    conflicting.verdict = Verdict::RequestChanges;
    for (id, duplicate) in [(9, vote(&model, binding, 1, 2, 1)), (10, conflicting)] {
        assert_eq!(
            model.import_vote(binding, row(id, duplicate)),
            Ok(ImportOutcome::Held(ImportGap::Duplicate))
        );
    }
    assert_eq!(model.reuse_report(binding).unwrap()[1].missing, 2);
    for family in [1, 2] {
        model
            .record_vote(vote(&model, binding, 9, family, 10 + family))
            .unwrap();
    }
    model.clone().push(binding).unwrap();
    let mut negative = vote(&model, binding, 1, 2, 8);
    negative.verdict = Verdict::RequestChanges;
    assert_eq!(
        model.import_vote(binding, row(8, negative.clone())),
        Ok(ImportOutcome::Negative)
    );
    assert_eq!(model.push(binding), Err(Refusal::Coverage));
    model.restart().unwrap();
    assert_eq!(
        model.import_vote(binding, row(8, negative)),
        Ok(ImportOutcome::Negative)
    );
    assert_eq!(model.import_count().unwrap(), 10);
    let report = model.reuse_report(binding).unwrap();
    assert_eq!(report[0].current, [Family(1)].into());
    assert!(report[0].negative);
    assert!(report.iter().all(|row| row.missing == 0));
}

#[test]
fn omitted_content_cannot_credit() {
    let binary_a = [0x10, 0x20];
    let binary_b = [0x30, 0x40];
    let summary = |binary: &[u8]| format!("bin/image {} bytes", binary.len());
    assert_ne!(binary_a, binary_b);
    assert_eq!(summary(&binary_a), summary(&binary_b));
    let digest = |text: String| {
        text.bytes()
            .fold(0u64, |hash, byte| hash.wrapping_mul(31) + u64::from(byte))
    };
    for (older_hunks, replacement_hunks) in [(vec![], vec![2]), (vec![1], vec![]), (vec![], vec![])]
    {
        let mut model = campaign();
        install(&mut model, batch(1, vec![input(1, 11, None)]));
        let mut old = scope(1);
        old.patch = digest(summary(&binary_a));
        old.hunks = older_hunks;
        let a = build(&mut model, 1, 10, 300, vec![old.clone(), scope(9)]);
        let source = a.candidate.binding;
        model.bind_manifest(a).unwrap();
        let receipt = vote(&model, source, 1, 1, 1);
        assert_eq!(receipt.family, receipt.serving);
        assert!(receipt.witnessed);
        model.abandon(1).unwrap();
        old.patch = digest(summary(&binary_b));
        old.hunks = replacement_hunks;
        let b = build(&mut model, 2, 10, 400, vec![old, scope(9)]);
        let dest = b.candidate.binding;
        model.bind_manifest(b).unwrap();
        assert_eq!(
            receipt.evidence.patch,
            model.scope_evidence(dest, ScopeId(1)).unwrap().patch
        );
        enable_import(&mut model);
        assert_eq!(
            model.import_vote(
                dest,
                ImportRow {
                    id: 1,
                    expected: source,
                    vote: receipt
                }
            ),
            Ok(ImportOutcome::Held(ImportGap::Missing))
        );
        assert!(model.reuse_report(dest).unwrap()[0].reused.is_empty());
    }
}

#[test]
fn campaign_refuses_skipped_intake() {
    let mut model = campaign();
    install(&mut model, batch(1, vec![input(2, 12, Some(part(1, 11)))]));
    install(&mut model, batch(2, vec![input(1, 11, None)]));
    assert_eq!(model.freeze(1, 4), Err(Refusal::NoEligibleParts));

    let mut model = campaign();
    install(
        &mut model,
        batch(1, vec![input(1, 11, None), input(2, 12, Some(part(1, 11)))]),
    );
    let chosen = model.freeze(1, 1).unwrap();
    assert_eq!(chosen, vec![part(1, 11), part(2, 12)]);
    let complete = manifest_input(candidate(&model, 1, 10, 300, chosen), vec![scope(1)]);
    let mut partial = complete.clone();
    partial.candidate.parts.pop();
    assert_eq!(model.bind_manifest(partial), Err(Refusal::Manifest));
    model.bind_manifest(complete).unwrap();
}
