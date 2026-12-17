use pg_train_model::*;

const MODEL_PATH: &str = "rust/pg-train-model/src/repair.rs";
const SPEC_PATH: &str = "docs/specs/TRAIN-SELECTION-MODEL.md";

pub fn main_run(order: u64, tip: u64) -> MainRun {
    MainRun {
        order,
        tip,
        green: true,
    }
}

pub fn campaign() -> Model {
    Model::new_campaign(
        main_run(1, 10),
        CampaignConfig {
            pin: PinRef(1),
            pin_tip: 100,
            published: 100,
            alpha: Ref(2),
            beta: Ref(3),
            policy: 1,
            planner: 2,
            limits: 3,
            key: Key(4),
            card_digest: 5,
            write_set: include_str!("../../../docs/specs/TRAIN-SELECTION-MODEL.tree.tsv")
                .lines()
                .skip(1)
                .map(|row| row.split('\t').next().unwrap().to_owned())
                .collect(),
            reviewers: Reviewers {
                writers: [Family(9)].into(),
                excluded: [Family(8)].into(),
            },
            audit_seed: 42,
        },
    )
}

pub fn part(id: u64, head: u64) -> PartHead {
    PartHead { id, head }
}

pub fn input(id: u64, head: u64, parent: Option<PartHead>) -> PartInput {
    PartInput {
        head: part(id, head),
        parent,
    }
}

pub fn batch(id: u64, parts: Vec<PartInput>) -> Intake {
    let proof = IntakeProof::Exact(
        parts
            .iter()
            .map(|&part| IntakeReceipt {
                part,
                family: Family(1),
                serving: Family(1),
                witnessed: true,
            })
            .collect(),
    );
    Intake {
        batch: BatchId(id),
        parts,
        proof,
    }
}

pub fn install(model: &mut Model, intake: Intake) {
    model.inventory(intake.clone()).unwrap();
    model.admit(intake).unwrap();
}

pub fn candidate(
    model: &Model,
    train: u64,
    base: u64,
    head: u64,
    parts: Vec<PartHead>,
) -> Candidate {
    Candidate {
        binding: Binding {
            train,
            base,
            head,
            tree: head + 1,
            manifest: head + 2,
        },
        pin: model.pin().unwrap(),
        alpha: Ref(2),
        beta: Ref(3),
        policy: model.policy_revision().unwrap(),
        planner: 2,
        limits: 3,
        parts,
    }
}

pub fn gate(model: &mut Model, candidate: &Candidate) {
    model
        .observe_gate(GateProof {
            binding: candidate.binding,
            policy: candidate.policy,
            exit: 0,
            status_head: candidate.binding.head,
            status: GateStatus::Success,
        })
        .unwrap();
}

pub fn take_suite(
    model: &mut Model,
    binding: Binding,
    run: u64,
    verdict: SuiteVerdict,
) -> SuiteReceipt {
    let attempt = Attempt { run, number: 1 };
    model.observe_attempt(binding, attempt).unwrap();
    let suite = SuiteReceipt {
        binding,
        attempt,
        verdict,
    };
    model.record_suite(suite).unwrap();
    suite
}

pub fn green(model: &mut Model, candidate: &Candidate, run: u64) -> Evidence {
    let binding = candidate.binding;
    let suite = take_suite(model, binding, run, SuiteVerdict::FullGreen);
    model.accept_delta(binding, run).unwrap();
    Evidence {
        replay: binding,
        suite,
        delta_seat: run,
    }
}

pub fn scope(id: u64, class: PathClass) -> ScopeInput {
    ScopeInput {
        id: ScopeId(id),
        class,
        changes: [Change::Source].into(),
        integration: class == PathClass::Integration,
        patch: id,
        hunks: vec![id],
        criteria: Some(1),
        targets: [id].into(),
    }
}

pub fn manifest_input(candidate: Candidate, scopes: Vec<ScopeInput>) -> ManifestInput {
    let ids: std::collections::BTreeSet<_> = scopes
        .iter()
        .flat_map(|s| s.targets.iter().copied())
        .collect();
    ManifestInput {
        candidate,
        scopes,
        classified: ids
            .iter()
            .map(|id| TargetPath {
                target: *id,
                path: *id,
                kind: TargetKind::AddedDeclaration,
            })
            .collect(),
        blobs: ids
            .iter()
            .map(|id| TargetBlobs {
                target: *id,
                definition: Some(*id),
                dependencies: [(*id, Some(1))].into(),
            })
            .collect(),
    }
}

pub fn vote(model: &Model, origin: Binding, scope: u64, family: u64, seat: u64) -> Vote {
    let scope = ScopeId(scope);
    Vote {
        origin,
        scope,
        family: Family(family),
        serving: Family(family),
        seat: SeatId(seat),
        version: 1,
        witnessed: true,
        verdict: Verdict::Pass,
        evidence: model.scope_evidence(origin, scope).unwrap().clone(),
    }
}

pub fn manifest(model: &mut Model, candidate: &Candidate) {
    let input = manifest_input(candidate.clone(), vec![scope(1, PathClass::Integration)]);
    model.bind_manifest(input).unwrap();
    for family in [1, 2] {
        let vote = vote(
            model,
            candidate.binding,
            1,
            family,
            candidate.binding.head * 10 + family,
        );
        model.record_vote(vote).unwrap();
    }
}

pub fn active_repair(model: &mut Model) {
    model
        .activate_repair(Rehearsal {
            main: 10,
            dry_head: 200,
            passed: true,
        })
        .unwrap();
}

pub fn repair(pin: Pin) -> RepairRequest {
    RepairRequest {
        pin,
        main: 10,
        pr: 1,
        head: 201,
        result: 11,
        dry_head: 200,
        keys: [Key(4)].into(),
        card_digest: 5,
        paths: [MODEL_PATH.to_owned(), SPEC_PATH.to_owned()].into(),
        patch: 55,
        dependencies: 56,
        criteria: 57,
        hunks: vec![1],
        checks: RepairChecks::Full { pr: 1, head: 201 },
        rebased_from: None,
        reviews: [1, 2]
            .map(|family| HandReview {
                pr: 1,
                head: 201,
                family: Family(family),
                serving: Family(family),
                witnessed: true,
                patch: 55,
                dependencies: 56,
                criteria: 57,
                verdict: Verdict::Pass,
            })
            .to_vec(),
    }
}

#[test]
fn repair_path_guards() {
    let mut model = campaign();
    let valid = repair(model.pin().unwrap());
    let inactive = Err(Refusal::RepairInactive);
    assert_eq!(model.merge_repair(valid.clone()), inactive);
    let dry = Rehearsal {
        main: 10,
        dry_head: 200,
        passed: true,
    };
    model.rehearse_repair(dry).unwrap();
    assert_eq!(model.merge_repair(valid.clone()), inactive);
    assert_eq!(
        model.activate_repair(Rehearsal {
            passed: false,
            ..dry
        }),
        Err(Refusal::RepairProof)
    );
    active_repair(&mut model);
    let mut invalid = Vec::new();
    let mut add = |edit: fn(&mut RepairRequest), refusal| {
        let mut request = valid.clone();
        edit(&mut request);
        invalid.push((request, refusal));
    };
    add(|r| r.reviews.clear(), Refusal::RepairReview);
    add(
        |r| r.reviews[1].verdict = Verdict::RequestChanges,
        Refusal::RepairReview,
    );
    add(|r| r.reviews.push(r.reviews[0]), Refusal::RepairReview);
    add(
        |r| {
            r.reviews[0].family = Family(9);
            r.reviews[0].serving = Family(9);
        },
        Refusal::RepairReview,
    );
    add(|r| r.reviews[0].witnessed = false, Refusal::RepairReview);
    add(|r| r.checks = RepairChecks::Affected, Refusal::RepairProof);
    add(
        |r| {
            r.head += 1;
            r.checks = RepairChecks::Full {
                pr: r.pr,
                head: r.head,
            };
        },
        Refusal::RepairReview,
    );
    add(
        |r| {
            r.keys.insert(Key(6));
        },
        Refusal::RepairScope,
    );
    add(|r| r.card_digest += 1, Refusal::RepairScope);
    add(
        |r| {
            r.paths.insert("src/other.rs".into());
        },
        Refusal::RepairScope,
    );
    add(|r| r.reviews[0].dependencies += 1, Refusal::RepairReview);
    add(|r| r.hunks.clear(), Refusal::RepairReview);
    for (request, refusal) in invalid {
        let before = format!("{model:?}");
        assert_eq!(model.merge_repair(request), Err(refusal));
        assert_eq!(format!("{model:?}"), before);
    }
    assert_eq!(model.deploy_split_size(false), Err(Refusal::RepairProof));
    let mut cherry_pick = valid.clone();
    cherry_pick.head += 10;
    cherry_pick.checks = RepairChecks::Full {
        pr: cherry_pick.pr,
        head: cherry_pick.head,
    };
    cherry_pick.rebased_from = Some(RepairRebase {
        source: (valid.pr, valid.head),
        target: (cherry_pick.pr, cherry_pick.head),
        main: 10,
    });
    model.clone().merge_repair(cherry_pick.clone()).unwrap();
    cherry_pick.reviews.pop();
    assert_eq!(
        model.clone().merge_repair(cherry_pick),
        Err(Refusal::RepairReview)
    );
    model.clone().merge_repair(valid.clone()).unwrap();
    model.deploy_split_size(true).unwrap();
    assert_eq!(model.merge_repair(valid.clone()), inactive);
    assert_eq!(model.repair_state(), Some(RepairState::SplitSize));

    install(&mut model, batch(1, vec![input(1, 31, None)]));
    let picked = model.freeze(1, 1).unwrap();
    let beta = candidate(&model, 1, 10, 300, picked);
    manifest(&mut model, &beta);
    gate(&mut model, &beta);
    model.push(beta.binding).unwrap();
    let red = take_suite(&mut model, beta.binding, 7, SuiteVerdict::Red);
    assert_eq!(model.repair_state(), Some(RepairState::SplitSize));
    assert_eq!(
        model.publish_go(Evidence {
            replay: beta.binding,
            suite: red,
            delta_seat: 7
        }),
        Err(Refusal::Suite(SuiteVerdict::Red))
    );
    let evidence = green(&mut model, &beta, 8);
    model.publish_go(evidence).unwrap();
    model.land(beta.binding).unwrap();
    assert_eq!(model.repair_state(), Some(RepairState::Expired));
    assert_eq!(model.merge_repair(valid), Err(Refusal::RepairInactive));
}

pub fn catch_up(model: &mut Model, old: Pin, repaired_main: u64, tip: u64) {
    let current = CatchUp {
        pin: old,
        repaired_main,
    };
    model
        .catch_up(
            current,
            Reconciliation::Merged {
                tip,
                retained: [old.tip, repaired_main].into(),
            },
        )
        .unwrap();
}

pub fn publish(model: &mut Model, expected: u64) {
    model
        .publish_pin(
            Publication {
                pin: model.pin().unwrap(),
                expected,
            },
            PushOutcome::Published,
        )
        .unwrap();
}
