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
