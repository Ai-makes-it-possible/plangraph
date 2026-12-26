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

#[cfg(unix)]
#[test]
/// Keeper serves text by default, so both CLI verbs must explicitly request JSON.
fn close_proof_regression_keeper_show_format() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    std::fs::write(&token, "fixture").unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.path().join("curl"),
        r#"#!/bin/sh
case "$*" in
  *'/show?'*'fmt=json'*) printf '{"key":"fixture:CASE","done_criteria":"Merged."}\n200' ;;
  *'/show?'*) printf 'fixture:CASE Merged.\n200' ;;
  *) exit 22 ;;
esac
"#,
    );
    for (verb, wanted) in [
        ("points", "Merged"),
        ("run", "host-sync policy is unreadable"),
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["close-proof", verb, "fixture:CASE"])
            .env_clear()
            .env("HOME", root.path())
            .env("PATH", root.path())
            .env("PG_URL", "http://127.0.0.1")
            .env("PG_TOKEN_FILE", &token)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stdout.contains(wanted) || stderr.contains(wanted),
            "{verb}: {stdout}{stderr}"
        );
        assert_eq!(output.status.success(), verb == "points");
    }
}

#[test]
/// CI validates each declaration against the checked-out test and release inventory.
fn close_proof_regression_acceptance_inventory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("acceptance.d")).unwrap();
    std::fs::create_dir(root.join("deploy")).unwrap();
    std::fs::write(
        root.join("deploy/manifest.toml"),
        include_str!("../../../deploy/manifest.toml"),
    )
    .unwrap();
    let path = root.join("acceptance.d/CASE.toml");
    let run = || {
        std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["close-proof", "validate-acceptance", root.to_str().unwrap()])
            .output()
            .unwrap()
    };
    std::fs::write(&path, r#"key = "fixture:CASE"
[[checks]]
point = "Reports health"
live = { command = ["plangraph", "health"], expected = "ok", timeout_secs = 1, computers = ["node-a"] }
"#).unwrap();
    let good = run();
    assert!(good.status.success(), "{:?}", good);
    std::fs::write(
        &path,
        r#"key = "fixture:CASE"
[[checks]]
point = "Reports health"
test = { file = "tests/sample.rs", name = "absent" }
"#,
    )
    .unwrap();
    let missing = run();
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr)
        .contains("test absent in tests/sample.rs is missing"));
    std::fs::write(path, r#"key = "fixture:CASE"
[[checks]]
point = "Reports health"
live = { command = ["foreign", "health"], expected = "ok", timeout_secs = 1, computers = ["node-a"] }
"#).unwrap();
    let foreign = run();
    assert!(!foreign.status.success());
    assert!(String::from_utf8_lossy(&foreign.stderr).contains("outside the install inventory"));
}
