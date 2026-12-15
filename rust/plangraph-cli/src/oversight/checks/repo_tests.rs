use super::repo::{candidates, red_signals, Candidate, FullStamp, Suite};
use crate::land::{
    main_gh,
    main_state::{Attempt, Job, Run},
};
use crate::oversight::finding::Severity;

#[test]
fn red_required_job_for_15_min_fires() {
    let matrix = main_gh::matrix_from_toml(main_gh::MATRIX).unwrap();
    let runs = vec![Run {
        id: 1,
        event: "push".into(),
        refname: "main".into(),
        fast: false,
        attempts: vec![Attempt {
            number: 1,
            status: "completed".into(),
            conclusion: Some("failure".into()),
            started: 100,
            concluded: 1000,
            tier: "hosted".into(),
            jobs: vec![Job {
                name: "ci-gate".into(),
                conclusion: Some("failure".into()),
                partial_log: false,
                tests: vec![],
            }],
        }],
    }];
    let (early, previous) = red_signals(&runs, &matrix, &Default::default(), 1899, 900);
    assert!(early.is_empty());
    assert_eq!(
        red_signals(&runs, &matrix, &previous, 1900, 900).0[0].severity,
        Severity::Urgent
    );
}

fn candidate() -> Candidate {
    Candidate {
        branch: "batch/fixture".into(),
        head: "a".repeat(40),
        tree: "c".repeat(40),
        seen: 1000,
        urgent: true,
    }
}

#[test]
fn candidate_without_full_stamp_fires() {
    let hosts = std::collections::BTreeSet::from(["builder-fixture".into()]);
    let suites = std::collections::BTreeSet::from(["required".into()]);
    let finding = candidates(&[candidate()], 2800, 1800, &hosts, &suites, |_| Ok(None)).unwrap();
    assert_eq!(finding[0].severity, Severity::Urgent);
}

#[test]
fn stamp_for_other_head_does_not_count() {
    let hosts = std::collections::BTreeSet::from(["builder-fixture".into()]);
    let suites = std::collections::BTreeSet::from(["required".into()]);
    let candidate = candidate();
    let right = FullStamp {
        version: 1,
        head: candidate.head.clone(),
        tree: candidate.tree.clone(),
        kind: "full".into(),
        host: "builder-fixture".into(),
        run_id: "fixture-run".into(),
        job_id: "fixture-job".into(),
        result: "pass".into(),
        suites: std::collections::BTreeMap::from([(
            "required".into(),
            Suite { cases: 4, exit: 0 },
        )]),
        finished_at: 1700,
        expires_at: Some(3000),
    };
    let check = |stamp: FullStamp| {
        candidates(
            std::slice::from_ref(&candidate),
            2800,
            1800,
            &hosts,
            &suites,
            |_| Ok(Some(stamp.clone())),
        )
        .unwrap()
    };
    assert!(check(right.clone()).is_empty());
    assert_eq!(
        check(FullStamp {
            head: "b".repeat(40),
            ..right.clone()
        })
        .len(),
        1
    );
    assert_eq!(
        check(FullStamp {
            tree: "d".repeat(40),
            ..right.clone()
        })
        .len(),
        1
    );
    assert_eq!(
        check(FullStamp {
            suites: Default::default(),
            ..right
        })
        .len(),
        1
    );
}
