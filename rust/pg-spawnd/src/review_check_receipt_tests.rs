use super::review_check_receipt::{observe, selection, Attempt, ExpectedTest};
use serde_json::{json, Value};
use std::{fs, path::Path};

const HEAD: &str = "1111111111111111111111111111111111111111";
const REPORT: &str = r#"<testsuites><testsuite name="fixture::cases"><testcase classname="fixture::cases" name="tests::witness"/></testsuite></testsuites>"#;
const TEST: &str = "tests::witness";

fn expected() -> Value {
    json!({"package":"fixture","binary_id":"fixture::cases","test_name":TEST})
}

fn suite(package: &str, binary: &str, test: &str, ignored: bool) -> Value {
    json!({
        "package-name":package, "binary-id":binary, "status":"listed",
        "testcases":{(test):{"ignored":ignored,"filter-match":{"status":"matches"}}}
    })
}

fn inventory(suites: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"rust-suites":suites})).unwrap()
}

fn good_inventory() -> Vec<u8> {
    inventory(json!({"fixture::cases":suite("fixture", "fixture::cases", TEST, false)}))
}

fn write_report(path: &Path, report: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, report).unwrap();
}

fn observe_fixture(
    expected: &ExpectedTest,
    report: &Path,
    list: &[u8],
    result: Option<&str>,
    run_ok: bool,
) -> (Result<Value, &'static str>, Vec<bool>) {
    let mut effects = Vec::new();
    let outcome = observe(expected, HEAD, report, |run| {
        effects.push(run);
        if !run {
            return Ok(list.to_vec());
        }
        if let Some(result) = result {
            write_report(report, result);
        }
        if run_ok {
            Ok(Vec::new())
        } else {
            Err("run_failed")
        }
    });
    (outcome, effects)
}

/// A zero exit is insufficient without one runnable inventory row and a matching passing case.
#[test]
fn review_check_receipt_refuses_empty_or_wrong_selection() {
    let target = tempfile::tempdir().unwrap();
    let report = target.path().join("nextest/ci/junit.xml");
    let expected = selection(Some(&expected()), None).unwrap().unwrap();

    let exact = suite("fixture", "fixture::cases", TEST, false);
    for (suites, reason) in [
        (json!({}), "no_match"),
        (
            json!({"other":suite("other", "fixture::cases", TEST, false)}),
            "no_match",
        ),
        (
            json!({"other":suite("fixture", "fixture::other", TEST, false)}),
            "no_match",
        ),
        (
            json!({"other":suite("fixture", "fixture::cases", "witness", false)}),
            "no_match",
        ),
        (json!({"first":exact,"second":exact}), "ambiguous_selection"),
        (
            json!({"ignored":suite("fixture", "fixture::cases", TEST, true)}),
            "ignored_test",
        ),
    ] {
        let (outcome, effects) =
            observe_fixture(&expected, &report, &inventory(suites), Some(REPORT), true);
        assert_eq!(outcome, Err(reason));
        assert_eq!(effects, [false]);
        assert!(!report.exists());
    }
    for (body, passes, reason) in [
        (None, true, "missing_report"),
        (Some("<testsuites>"), true, "invalid_report"),
        (
            Some("<!DOCTYPE testsuites><testsuites/>"),
            true,
            "invalid_report",
        ),
        (Some(REPORT), false, "run_failed"),
        (Some("<testsuites/>"), true, "report_selection_mismatch"),
    ] {
        let (outcome, effects) =
            observe_fixture(&expected, &report, &good_inventory(), body, passes);
        assert_eq!(outcome, Err(reason));
        assert_eq!(effects, [false, true]);
        if report.exists() {
            fs::remove_file(&report).unwrap();
        }
    }
    for body in [
        REPORT.replace("/></testsuite>", "><skipped/></testcase></testsuite>"),
        REPORT.replace("/></testsuite>", "><failure/></testcase></testsuite>"),
        REPORT.replace("/></testsuite>", "><error/></testcase></testsuite>"),
        REPORT.replace(TEST, "tests::other"),
        REPORT.replace("fixture::cases", "fixture::other"),
        REPORT.replace(
            "</testsuite>",
            &format!("<testcase classname=\"fixture::cases\" name=\"{TEST}\"/></testsuite>"),
        ),
    ] {
        let (outcome, _) =
            observe_fixture(&expected, &report, &good_inventory(), Some(&body), true);
        assert_eq!(outcome, Err("report_selection_mismatch"));
        fs::remove_file(&report).unwrap();
    }
}

/// Retry must retain the request and use the current attempt's report.
#[test]
fn review_check_receipt_binds_native_retry_to_head_and_identity() {
    let target = tempfile::tempdir().unwrap();
    let earlier = target.path().join("earlier/nextest/ci/junit.xml");
    let current = target.path().join("current/nextest/ci/junit.xml");
    let tuple = expected();
    let expected = selection(Some(&tuple), Some(&tuple)).unwrap().unwrap();
    assert!(selection(None, None).unwrap().is_none());
    assert_eq!(
        selection(None, Some(&tuple)).unwrap_err(),
        "changed_expectation"
    );
    let mut changed = tuple.clone();
    changed["test_name"] = json!("tests::other");
    assert_eq!(
        selection(Some(&changed), Some(&tuple)).unwrap_err(),
        "changed_expectation"
    );

    write_report(&earlier, REPORT);
    let (outcome, effects) = observe_fixture(&expected, &current, &good_inventory(), None, true);
    assert_eq!(outcome, Err("missing_report"));
    assert_eq!(effects, [false, true]);
    assert_eq!(fs::read_to_string(&earlier).unwrap(), REPORT);

    write_report(&current, REPORT);
    let (outcome, effects) = observe_fixture(&expected, &current, &good_inventory(), None, true);
    assert_eq!(outcome, Err("stale_report"));
    assert!(effects.is_empty());
    assert_eq!(fs::read_to_string(&current).unwrap(), REPORT);
    fs::remove_file(&current).unwrap();

    let (outcome, effects) =
        observe_fixture(&expected, &current, &good_inventory(), Some(REPORT), true);
    assert_eq!(effects, [false, true]);
    let receipt = outcome.unwrap();
    assert_eq!(receipt["head_sha"], HEAD);
    for field in ["package", "binary_id", "test_name"] {
        assert_eq!(receipt[field], tuple[field]);
    }
    assert_eq!(receipt["test_count"], 1);
    for field in ["list_ms", "run_ms"] {
        assert!(receipt[field].is_u64());
    }

    let previous =
        json!({"head_sha":HEAD,"review_expected_test":tuple,"review_check_receipt":receipt});
    let attempt = |requested, head, dry_run| Attempt {
        requested,
        previous: Some(&previous),
        head,
        checkout: None,
        dry_run,
    };
    let refused = attempt(Some(&tuple), Some("another-head"), false)
        .admit()
        .unwrap_err()
        .into_error_data();
    assert_eq!(refused.code.0, -32602);
    assert_eq!(refused.data.unwrap()["type"], "ParameterRefused");
    assert_eq!(
        refused.message,
        "review_check_receipt_refused: changed_head"
    );
    let lost = attempt(None, Some(HEAD), false)
        .admit()
        .unwrap_err()
        .into_error_data();
    assert_eq!(
        lost.message,
        "review_check_receipt_refused: changed_expectation"
    );
    assert!(attempt(Some(&tuple), Some(HEAD), true)
        .admit()
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))
        .is_none());
}

/// Admission must run the selected test in a verified linked checkout before returning a receipt.
#[cfg(unix)]
#[test]
fn observed_tests_run_in_verified_worktree() {
    use pg_worker_core::{executable_test_support, git_test_support};
    use std::process::Command;

    const CHILD: &str = "PG_TEST_OBSERVED_RECEIPT_FIXTURE";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = Path::new(&root);
        let checkout = root.join("checkout");
        let head = fs::read_to_string(root.join("head")).unwrap();
        let witness = expected();
        let admit = |head, dry_run| {
            Attempt {
                requested: Some(&witness),
                previous: None,
                head: Some(head),
                checkout: Some(&checkout),
                dry_run,
            }
            .admit()
        };
        let admit_ok = |head, dry_run| {
            admit(head, dry_run)
                .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))
        };
        assert!(admit_ok(&head, true).is_none());
        assert_eq!(
            admit(HEAD, false).unwrap_err().into_error_data().message,
            "review_check_receipt_refused: checkout_head_mismatch"
        );
        assert!(!root.join("calls").exists());
        let actual = admit_ok(&head, false).unwrap();
        assert_eq!(actual["head_sha"], head);
        assert_eq!(actual["test_count"], 1);
        for key in ["package", "binary_id", "test_name"] {
            assert_eq!(actual[key], witness[key]);
        }
        assert_eq!(
            fs::read_to_string(root.join("calls")).unwrap(),
            "list\nrun\n"
        );
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("source");
    fs::create_dir_all(source.join("rust")).unwrap();
    fs::write(source.join("rust/Cargo.toml"), "[workspace]\n").unwrap();
    let git = |args: &[&str]| {
        let output = git_test_support::command(&source)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["add", "rust/Cargo.toml"]);
    git(&["commit", "-qm", "fixture"]);
    git(&["worktree", "add", "-q", "--detach", "../checkout"]);
    fs::write(root.join("head"), git(&["rev-parse", "HEAD"])).unwrap();
    fs::write(root.join("inventory.json"), good_inventory()).unwrap();
    fs::write(root.join("report.xml"), REPORT).unwrap();
    executable_test_support::write_script(
        root,
        "cargo",
        r#"#!/bin/sh
set -eu
fixture=$PG_TEST_OBSERVED_RECEIPT_FIXTURE
checkout_dir=$fixture/checkout/rust
test "$(pwd -P)" = "$(cd "$checkout_dir" && pwd -P)"
test "$1" = nextest
phase=$2
shift 2
filter=
tool_config=
while test "$#" -gt 0; do
    case "$1" in
        -E) filter=$2; shift ;;
        --tool-config-file) tool_config=$2; shift ;;
    esac
    shift
done
test "$filter" = 'package(=fixture) & binary_id(=fixture::cases) & test(=tests::witness)'
printf '%s\n' "$phase" >> "$fixture/calls"
if test "$phase" = list; then
    cat "$fixture/inventory.json"
else
    test "$phase" = run
    report=$(sed -n 's/^dir = "\(.*\)"$/\1/p' "${tool_config#plangraph-review:}")
    test -n "$report"
    report=$report/ci
    mkdir -p "$report"
    cp "$fixture/report.xml" "$report/junit.xml"
fi
"#,
    );
    let path = std::env::join_paths(
        std::iter::once(root.to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            concat!(module_path!(), "::observed_tests_run_in_verified_worktree")
                .split_once("::")
                .unwrap()
                .1,
        ])
        .env(CHILD, root)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        fs::read_to_string(root.join("calls")).unwrap(),
        "list\nrun\n"
    );
}

/// The initial run refuses a targeted review before any start when it cannot isolate the test.
#[test]
fn review_check_receipt_refuses_unisolated_start() {
    use crate::{cli_review::Dispatch, launch::LaunchSpec, runs::Runs};
    use pg_worker_core::run::{
        record::new_run_id,
        supervise::Config,
        supervisor::{Supervisor, SupervisorCfg},
    };
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let runs = Runs::new(Arc::new(
        Supervisor::new(SupervisorCfg::new(Config {
            state_dir: dir.path().into(),
            ..Config::default()
        }))
        .unwrap(),
    ));
    let request = json!({"card":{"expected_test":expected()}});
    let dispatch = Dispatch {
        head: HEAD.into(),
        binding: None,
    };
    let run_id = new_run_id();
    let refusal = runs
        .start_prepared(
            dir.path(),
            request.as_object().unwrap(),
            "fixture",
            &json!("review"),
            &Value::Null,
            &json!({"harness":"claude"}),
            &run_id,
            "job-fixture",
            LaunchSpec {
                argv: Vec::new(),
                cwd: dir.path().into(),
                env: Default::default(),
                stdin: None,
                prompt: None,
                warnings: None,
                events: None,
                max_request_tokens: None,
                split_inline_diff: false,
            },
            Some(&dispatch),
            &json!({}),
            false,
            None,
        )
        .unwrap_err()
        .into_error_data();
    assert_eq!(refusal.code.0, -32602);
    let data = refusal.data.unwrap();
    assert_eq!(data["type"], "ParameterRefused");
    assert_eq!(data["exit_code"], 2);
    assert_eq!(
        refusal.message,
        "review_check_receipt_refused: missing_isolated_checkout"
    );
    assert!(!dir
        .path()
        .join("runs")
        .join(run_id)
        .join("record.json")
        .exists());
}

/// Admit the witness test of a real crate at `source`, built under `target`, in a child process.
#[cfg(unix)]
fn replay(root: &Path, source: &str) -> String {
    use pg_worker_core::git_test_support;
    let repo = root.join("source");
    let rust = repo.join("rust");
    fs::create_dir_all(rust.join("src")).unwrap();
    fs::create_dir_all(rust.join(".config")).unwrap();
    for (path, text) in [
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[workspace]\n",
        ),
        (
            "Cargo.lock",
            "version = 4\n\n[[package]]\nname = \"fixture\"\nversion = \"0.0.0\"\n",
        ),
        (
            ".config/nextest.toml",
            "[profile.ci.junit]\npath = \"junit.xml\"\n",
        ),
        ("src/lib.rs", source),
    ] {
        fs::write(rust.join(path), text).unwrap();
    }
    let git = |args: &[&str]| {
        let output = git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["add", "rust"]);
    git(&["commit", "-qm", "fixture"]);
    git(&["worktree", "add", "-q", "--detach", "../checkout"]);
    fs::write(root.join("head"), git(&["rev-parse", "HEAD"])).unwrap();
    // The toolchain's own cargo, so no host wrapper queues this build behind the running one.
    let cargo = Path::new(env!("CARGO")).parent().unwrap();
    let path = std::env::join_paths(
        std::iter::once(cargo.to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "--nocapture",
            concat!(module_path!(), "::compile_failure_is_not_behavioral_red")
                .split_once("::")
                .unwrap()
                .1,
        ])
        .env(REPLAY, root)
        .env("PATH", path)
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{output:?}");
    text.lines()
        .find_map(|line| {
            line.split_once("refusal=")
                .map(|(_, reason)| reason.to_owned())
        })
        .unwrap_or_else(|| panic!("{output:?}"))
}

#[cfg(unix)]
const REPLAY: &str = "PG_TEST_REPLAY_FIXTURE";

/// A build that failed ran no test; only a compiled test that ran and failed is a red run.
#[cfg(unix)]
#[test]
fn compile_failure_is_not_behavioral_red() {
    if let Some(root) = std::env::var_os(REPLAY) {
        let root = Path::new(&root);
        let head = fs::read_to_string(root.join("head")).unwrap();
        let witness =
            json!({"package":"fixture","binary_id":"fixture","test_name":"tests::witness"});
        let refusal = Attempt {
            requested: Some(&witness),
            previous: None,
            head: Some(&head),
            checkout: Some(&root.join("checkout")),
            dry_run: false,
        }
        .admit()
        .unwrap_err()
        .into_error_data()
        .message;
        println!("refusal={refusal}");
        return;
    }

    for (body, reason, ran) in [
        ("let _: u8 = \"not a number\";", "list_failed", false),
        ("assert_eq!(1, 2);", "run_failed", true),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("witness-ran");
        let source = format!(
            "#[cfg(test)]\nmod tests {{\n    #[test]\n    fn witness() {{\n        \
             std::fs::write({marker:?}, \"\").unwrap();\n        {body}\n    }}\n}}\n"
        );
        assert_eq!(
            replay(tmp.path(), &source),
            format!("review_check_receipt_refused: {reason}")
        );
        assert_eq!(marker.exists(), ran, "{reason}");
    }
}
