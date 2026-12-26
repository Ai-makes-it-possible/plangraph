use super::*;
use serde_json::json;

const REPO: &str = "fixture/repo";

/// Create an isolated tree so provenance is exercised through the production Git reads.
fn tree() -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    let source = Source {
        repo: repo.path(),
        deadline: Instant::now() + Duration::from_secs(15),
    };
    source.git(&["init", "-q"]).unwrap();
    fs::write(repo.path().join("result.md"), "research output").unwrap();
    commit(&source);
    let revision = source.git(&["rev-parse", "HEAD"]).unwrap().trim().into();
    (repo, revision)
}

/// Commit tracked fixture content under an explicit identity.
fn commit(source: &Source<'_>) {
    source.git(&["add", "."]).unwrap();
    source
        .git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "fixture",
        ])
        .unwrap();
}

#[test]
/// The full endpoints sent to gh include the repository exactly once.
fn close_proof_regression_merge_run_endpoints() {
    let source = Source {
        repo: Path::new("."),
        deadline: Instant::now() + Duration::from_secs(5),
    };
    github::with_fixture_command(
        |program, args| {
            assert_eq!(program, "gh");
            let value = json!({
                "id": 17, "event": "merge_group", "head_branch": "gh-readonly-queue/main/fixture", "head_sha": "merge",
                "head_repository": {"full_name": REPO}, "status": "completed",
                "conclusion": "success", "path": ".github/workflows/tests.yml", "run_attempt": 1
            });
            match args {
                ["api", "repos/fixture/repo/actions/runs/17"] => Ok(value.to_string()),
                ["api", "repos/fixture/repo/actions/workflows/tests.yml/runs?head_sha=merge&per_page=30"] =>
                {
                    let mut push = value.clone();
                    push["id"] = json!(19);
                    push["event"] = json!("push");
                    push["head_branch"] = json!("main");
                    Ok(json!({"workflow_runs": [push, value]}).to_string())
                }
                ["run", "download", "17", "--repo", REPO, "--pattern", "rust-junit-shard-*", "--dir", _] => {
                    Ok(String::new())
                }
                _ => panic!("unexpected request {args:?}"),
            }
        },
        || {
            assert_eq!(source.merge_run(REPO, "merge", Some(17)), Some(17));
            assert_eq!(source.merge_run(REPO, "merge", None), Some(17));
            super::super::source_report::Reports::download(REPO, 17, source.deadline);
        },
    );
}

#[test]
/// A changed ignored test cannot pass without a passing report row.
fn close_proof_regression_changed_ignored_test() {
    let (repo, _) = tree();
    let source = Source {
        repo: repo.path(),
        deadline: Instant::now() + Duration::from_secs(10),
    };
    fs::create_dir(repo.path().join("tests")).unwrap();
    fs::write(
        repo.path().join("tests/sample.rs"),
        "#[test]\n#[ignore]\nfn named() {}\n",
    )
    .unwrap();
    commit(&source);
    let merge = source.git(&["rev-parse", "HEAD"]).unwrap();
    let plan = Acceptance::parse(
        "CASE",
        br#"
key = "fixture:CASE"
[[checks]]
point = "Works"
test = { file = "tests/sample.rs", name = "named" }
"#,
    )
    .unwrap();
    let item = Item {
        key: "fixture:CASE",
        kind: "lane",
        done: "By test: Works.",
        evidence_kinds: &[],
    };
    github::with_fixture_command(
        |_, _| Err("report unavailable".into()),
        || {
            let (proofs, missing) = source.tests(
                REPO,
                merge.trim(),
                &[(merge.trim(), Some(17))],
                &plan,
                &item,
            );
            assert!(
                proofs.is_empty(),
                "the file change was treated as a passing test"
            );
            assert_eq!(missing.len(), 1);
        },
    );
}

#[test]
/// A research goal naming two results requires both pinned artifacts.
fn close_proof_regression_all_research_files() {
    let (repo, first) = tree();
    let source = Source {
        repo: repo.path(),
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let point = "Publish `result.md` and `findings.md` using `--format`";
    assert!(source.research_file(&first, point).is_none());
    fs::write(repo.path().join("findings.md"), "supporting evidence").unwrap();
    commit(&source);
    let second = source.git(&["rev-parse", "HEAD"]).unwrap();
    let paths = source.research_file(second.trim(), point).unwrap();
    assert!(paths.contains("result.md") && paths.contains("findings.md"));
}

#[test]
/// A later main report can prove the same case even when the merge report skipped it.
fn close_proof_regression_a_later_main_run_can_prove_a_test() {
    let (repo, _) = tree();
    let source = Source {
        repo: repo.path(),
        deadline: Instant::now() + Duration::from_secs(60),
    };
    for (file, body) in [
        ("src/lib.rs", "mod checks;\n"),
        ("src/checks.rs", "#[test]\nfn unit() {}\n"),
        (
            "tests/sample.rs",
            "#[path = \"sample/checks.rs\"]\nmod checks;\n",
        ),
        ("tests/sample/checks.rs", "#[test]\nfn integration() {}\n"),
    ] {
        let path = repo.path().join("rust/example").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    fs::write(
        repo.path().join("rust/example/Cargo.toml"),
        "[package]\nname = \"example\"\n",
    )
    .unwrap();
    commit(&source);
    let merge = source.git(&["rev-parse", "HEAD"]).unwrap();
    fs::write(repo.path().join("new.md"), "later main checkout").unwrap();
    commit(&source);
    let main = source
        .git(&["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_owned();
    let plan = Acceptance::parse(
        "CASE",
        br#"
key = "fixture:CASE"
[[checks]]
point = "Works"
test = { file = "rust/example/tests/sample/checks.rs", name = "checks::integration" }
[[checks]]
point = "Unit works"
test = { file = "rust/example/src/checks.rs", name = "unit" }
"#,
    )
    .unwrap();
    let item = Item {
        key: "fixture:CASE",
        kind: "lane",
        done: "By test: Works; Unit works.",
        evidence_kinds: &[],
    };
    let revision = main.clone();
    github::with_fixture_command(
        move |_, args| {
            match args {
            ["api", "repos/fixture/repo/actions/runs/17"] => {
                Ok(json!({"id":17,"run_attempt":1,"event":"merge_group","head_branch":"gh-readonly-queue/main/fixture"}).to_string())
            }
            ["api", "repos/fixture/repo/actions/runs/18"] => {
                Ok(json!({"id":18,"run_attempt":1,"event":"merge_group","head_branch":"gh-readonly-queue/main/fixture"}).to_string())
            }
            ["api", "repos/fixture/repo/actions/workflows/tests.yml/runs?event=merge_group&status=success&per_page=30"] => {
                Ok(json!({"workflow_runs": [{
                    "id":18,"head_sha":revision,"head_branch":"gh-readonly-queue/main/fixture","event":"merge_group",
                    "head_repository":{"full_name":REPO},"status":"completed",
                    "conclusion":"success","path":".github/workflows/tests.yml"
                }]})
                .to_string())
            }
            ["run", "download", run, "--repo", REPO, "--pattern", "rust-junit-shard-*", "--dir", dir] =>
            {
                let path = Path::new(dir).join("rust-junit-shard-1");
                fs::create_dir(&path).unwrap();
                let result = if *run == "17" { "<skipped/>" } else { "" };
                fs::write(path.join("junit.xml"), format!(r#"<testsuites>
                    <testsuite name="example::sample"><testcase name="checks::integration">{result}</testcase></testsuite>
                    <testsuite name="example"><testcase name="checks::unit">{result}</testcase></testsuite>
                    </testsuites>"#)).unwrap();
                Ok(String::new())
            }
            _ => panic!("unexpected request {args:?}"),
        }
        },
        || {
            let (proofs, missing) =
                source.tests(REPO, &main, &[(merge.trim(), Some(17))], &plan, &item);
            assert!(missing.is_empty(), "{missing:?}");
            assert_eq!(proofs.len(), 2);
            assert!(proofs.iter().all(|proof| proof.run == 18));
        },
    );
}
