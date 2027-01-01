//! `execute` with a stand-in `cargo` that lists and runs one test per binary.
use super::*;
use std::os::unix::fs::PermissionsExt;

const CARGO: &str = r#"#!/bin/sh
dir=$(dirname "$0")
bin=""
prev=""
for arg in "$@"; do
  [ "$prev" = "--test" ] && bin=$arg
  prev=$arg
done
case " $* " in *" --doc "*)
  echo "doc $prev" >> "$dir/log"
  if [ -f "$dir/has-doc" ]; then echo "test $prev ... ok"; exit 0; fi
  echo "error: no tests to run" >&2
  exit 4 ;;
esac
if [ "$2" = "list" ]; then
  echo "list $bin" >> "$dir/log"
  [ -f "$dir/has-$bin" ] && echo "demo::$bin t"
  exit 0
fi
echo "run $bin" >> "$dir/log"
if [ -f "$dir/has-$bin" ]; then
  echo "        PASS [   0.0s] demo::$bin t" >&2
  exit 0
fi
echo "error: no tests to run" >&2
exit 4
"#;

struct Fixture {
    checkout: tempfile::TempDir,
    tools: tempfile::TempDir,
}

fn fixture(having: &[&str]) -> Fixture {
    let checkout = tempfile::tempdir().unwrap();
    let rust = checkout.path().join("rust");
    std::fs::create_dir_all(rust.join("demo")).unwrap();
    std::fs::write(
        rust.join("Cargo.toml"),
        "[workspace]\nmembers = [\"demo\"]\n",
    )
    .unwrap();
    std::fs::write(
        rust.join("demo/Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let tools = tempfile::tempdir().unwrap();
    let cargo = tools.path().join("cargo");
    std::fs::write(&cargo, CARGO).unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    for binary in having {
        std::fs::write(tools.path().join(format!("has-{binary}")), "").unwrap();
    }
    Fixture { checkout, tools }
}

fn replay(fixture: &Fixture) -> (Result<(), String>, Vec<String>) {
    let checks: BTreeSet<Check> = ["demo::old t", "demo::new t"]
        .map(|selector| Check::Rust(selector.into()))
        .into();
    replay_checks(fixture, checks)
}

fn replay_checks(fixture: &Fixture, checks: BTreeSet<Check>) -> (Result<(), String>, Vec<String>) {
    let cargo = fixture.tools.path().join("cargo");
    let result = execute_with(
        fixture.checkout.path(),
        checks,
        &|| Command::new("python3"),
        cargo.to_str().unwrap(),
    );
    let log = std::fs::read_to_string(fixture.tools.path().join("log")).unwrap_or_default();
    (result, log.lines().map(str::to_owned).collect())
}

/// The old binary lost the test, the new one has it: only the new one runs it.
#[test]
fn a_moved_test_passes_through_the_binary_that_has_it() {
    let (result, log) = replay(&fixture(&["new"]));
    result.unwrap();
    assert!(log.contains(&"run new".to_owned()), "{log:?}");
    assert!(!log.contains(&"run old".to_owned()), "{log:?}");
}

/// Both binaries lost the test: neither skips for the other, the replay fails.
#[test]
fn a_deleted_test_fails_instead_of_both_binaries_skipping_each_other() {
    let (result, log) = replay(&fixture(&[]));
    let error = result.unwrap_err();
    assert!(error.contains("no tests to run"), "{error}");
    assert!(log.iter().any(|line| line.starts_with("run ")), "{log:?}");
}

/// A test still in both binaries is replayed by both.
#[test]
fn a_test_kept_in_both_binaries_runs_in_both() {
    let (result, log) = replay(&fixture(&["old", "new"]));
    result.unwrap();
    assert!(log.contains(&"run old".to_owned()) && log.contains(&"run new".to_owned()));
}

/// One failed unit test and one failed doc test in one `--no-fail-fast` step: both are replayed.
#[test]
fn a_doc_test_failure_beside_a_unit_failure_is_replayed_too() {
    let log = concat!(
        "     Running unittests src/lib.rs (target/debug/deps/demo-1)\n",
        "running 1 test\n",
        "test tests::red ... FAILED\n",
        "failures:\n    tests::red\n",
        "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n",
        "error: test failed, to rerun pass `-p demo --lib`\n",
        "   Doc-tests demo\n",
        "running 1 test\n",
        "test src/lib.rs - documented (line 3) ... FAILED\n",
        "failures:\n    src/lib.rs - documented (line 3)\n",
        "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n",
        "error: test failed, to rerun pass `-p demo --doc`\n",
        "error: 2 targets failed:\n    `-p demo --lib`\n    `-p demo --doc`\n",
    );
    let checks = super::named_failures::checked(log).unwrap();
    assert_eq!(
        checks,
        BTreeSet::from([
            Check::Rust("demo tests::red".into()),
            Check::Doc("demo src/lib.rs - documented (line 3)".into()),
        ])
    );
    let doc = BTreeSet::from([Check::Doc("demo src/lib.rs - documented (line 3)".into())]);
    let (result, log) = replay_checks(&fixture(&["doc"]), doc.clone());
    result.unwrap();
    assert_eq!(log, ["doc src/lib.rs - documented (line 3)"]);
    let (result, _) = replay_checks(&fixture(&[]), doc);
    assert!(result.unwrap_err().contains("no tests to run"));
}

/// A failed name that no hint or list entry binds refuses with its name.
#[test]
fn a_failed_name_that_binds_to_nothing_refuses_with_its_name() {
    let doc = concat!(
        "   Doc-tests demo\n",
        "test src/lib.rs - lost (line 9) ... FAILED\n",
    );
    let error = super::named_failures::checked(doc).unwrap_err();
    assert!(error.contains("src/lib.rs - lost (line 9)"), "{error}");
    let unit = "     Running unittests src/lib.rs (x)\ntest tests::lost ... FAILED\n";
    let error = super::named_failures::checked(unit).unwrap_err();
    assert!(error.contains("tests::lost"), "{error}");
}
