use plangraph_cli::close_proof::{
    points, Acceptance, Check, Item, PointKind, Proofs, Refusal, TestProof,
};
use std::collections::BTreeSet;

#[path = "close_proof/watch.rs"]
mod watch;

#[test]
fn a_done_text_is_split_into_its_points() {
    let actual = points(
        "Merged, CI green, reviewed outside every writer family. \
         By test: The default is 1.5 seconds; The report is written to state.json. \
         Live: The new command prints ready; A repeat leaves the service ready.",
    );
    let actual: Vec<_> = actual
        .iter()
        .map(|point| (point.kind, point.words))
        .collect();
    assert_eq!(
        actual,
        [
            (PointKind::Merge, "Merged"),
            (PointKind::Ci, "CI green"),
            (PointKind::Review, "reviewed outside every writer family"),
            (PointKind::Test, "The default is 1.5 seconds"),
            (PointKind::Test, "The report is written to state.json"),
            (PointKind::Live, "The new command prints ready"),
            (PointKind::Live, "A repeat leaves the service ready"),
        ]
    );
}

#[test]
fn three_points_two_proofs_stays_open_and_names_the_third() {
    let item = Item {
        key: "fixture:THREE",
        kind: "lane",
        done: "By test: First; Second; Third.",
        evidence_kinds: &[],
    };
    let plan = Acceptance::parse(
        "THREE",
        br#"
key = "fixture:THREE"
[[checks]]
point = "First"
test = { file = "rust/example/tests/sample.rs", name = "first" }
[[checks]]
point = "Second"
test = { file = "rust/example/tests/sample.rs", name = "second" }
"#,
    )
    .unwrap();
    let tests = plan
        .validate(&item, |_| true, |_| None)
        .unwrap()
        .into_iter()
        .zip(["First", "Second"])
        .map(|(check, point)| {
            let Check::Test(test) = check else {
                panic!("expected a test");
            };
            TestProof {
                test: test.clone(),
                run: 1,
                point: point.into(),
                acceptance_digest: plan.digest().into(),
            }
        })
        .collect();
    let proofs = Proofs {
        merged: true,
        ci_run: Some(1),
        reviewed: true,
        tests,
        ..Proofs::default()
    };
    assert_eq!(
        proofs.decide(&item, Some(&plan)),
        Err(Refusal(vec!["Third".into()])),
    );
}

#[test]
fn a_missing_test_is_refused() {
    let item = Item {
        key: "fixture:MISSING",
        kind: "lane",
        done: "By test: Named.",
        evidence_kinds: &[],
    };
    let plan = Acceptance::parse(
        "MISSING",
        br#"
key = "fixture:MISSING"
[[checks]]
point = "Named"
test = { file = "rust/example/tests/sample.rs", name = "missing" }
"#,
    )
    .unwrap();
    assert!(plan
        .validate(&item, |_| false, |_| None)
        .unwrap_err()
        .contains("missing"));
}

#[test]
fn a_program_outside_the_receipt_is_refused() {
    let item = Item {
        key: "fixture:OUTSIDE",
        kind: "lane",
        done: "Live: Healthy.",
        evidence_kinds: &[],
    };
    let plan = Acceptance::parse(
        "OUTSIDE",
        br#"
key = "fixture:OUTSIDE"
[[checks]]
point = "Healthy"
live = { command = ["foreign", "health"], expected = "ok\n", timeout_secs = 2, computers = ["node-a"] }
"#,
    )
    .unwrap();
    assert!(plan
        .validate(&item, |_| false, |_| Some(BTreeSet::from(["other".into()])))
        .unwrap_err()
        .contains("outside the release receipt"));
}

#[test]
fn a_decision_row_alone_closes_no_code_item() {
    let item = Item {
        key: "fixture:CODE",
        kind: "lane",
        done: "Merged, CI green, reviewed outside every writer family. By test: Works.",
        evidence_kinds: &["decision".into()],
    };
    assert!(Proofs {
        verified_decision: true,
        ..Proofs::default()
    }
    .decide(&item, None)
    .is_err());
}

#[test]
fn an_owner_question_still_closes_on_its_decision() {
    let item = Item {
        key: "fixture:QUESTION",
        kind: "decision",
        done: "The owner records a choice.",
        evidence_kinds: &["decision".into()],
    };
    assert!(Proofs {
        verified_decision: true,
        ..Proofs::default()
    }
    .decide(&item, None)
    .is_ok());
}

#[test]
fn repository_acceptance_files_name_real_tests_and_installed_programs() {
    use plangraph_cli::{close_proof::named_test, deploy_manifest::Manifest};
    use std::{fs, path::Path};

    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let programs: BTreeSet<_> = Manifest::load_from_repo(&repo)
        .unwrap()
        .binary
        .into_iter()
        .filter(|binary| binary.not_deployed.is_none())
        .map(|binary| binary.bin)
        .collect();
    for entry in fs::read_dir(repo.join("acceptance.d")).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
            continue;
        }
        assert!(
            entry.file_type().unwrap().is_file(),
            "{} must be a regular file",
            path.display()
        );
        let id = path.file_stem().unwrap().to_str().unwrap();
        let checked = Acceptance::parse(id, &fs::read(&path).unwrap()).and_then(|plan| {
            plan.validate_sources(
                |test| {
                    let source = repo.join(&test.file);
                    source
                        .canonicalize()
                        .is_ok_and(|file| file.starts_with(repo.canonicalize().unwrap()))
                        && fs::read_to_string(source).is_ok_and(|text| named_test(test, &text))
                },
                |program| programs.contains(program),
            )
        });
        assert!(
            checked.is_ok(),
            "{}: {}",
            path.display(),
            checked.unwrap_err()
        );
    }
}

#[test]
fn an_item_with_nothing_to_install_closes_after_a_green_merge() {
    let plan = Acceptance::parse(
        "DOCS",
        br#"
key = "fixture:DOCS"
[[checks]]
point = "Documented behavior is exercised"
test = { file = "rust/example/tests/docs.rs", name = "documented_behavior" }
"#,
    )
    .unwrap();
    let item = Item {
        key: "fixture:DOCS",
        kind: "lane",
        done: "By test: Documented behavior is exercised.",
        evidence_kinds: &[],
    };
    let Check::Test(test) = plan
        .validate(
            &item,
            |test| {
                plangraph_cli::close_proof::named_test(test, "#[test]\nfn documented_behavior() {}")
            },
            |_| None,
        )
        .unwrap()[0]
    else {
        panic!("expected the declared test");
    };
    let mut proofs = Proofs {
        merged: true,
        reviewed: true,
        tests: vec![TestProof {
            test: test.clone(),
            run: 42,
            point: "Documented behavior is exercised".into(),
            acceptance_digest: plan.digest().into(),
        }],
        ..Proofs::default()
    };
    assert!(proofs.decide(&item, Some(&plan)).is_err());
    proofs.ci_run = Some(41);
    assert!(proofs.decide(&item, Some(&plan)).is_err());
    proofs.ci_run = Some(42);
    assert!(proofs.decide(&item, Some(&plan)).is_ok());
}
