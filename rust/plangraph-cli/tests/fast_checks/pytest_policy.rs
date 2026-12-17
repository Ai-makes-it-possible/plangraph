use super::{fast_checks_with_fixture_target, git, Fixture};
use std::fs;

#[test]
fn affected_merge_build_tests_plan_the_spawner_launcher() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root)
        .args([
            "fast-checks",
            "--plan",
            "--files",
            "tests/test_merge_batch_build.py",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan = String::from_utf8(output.stdout).unwrap();
    let build = plan.find("fleet-spawnd: cargo build").expect(&plan);
    assert!(build < plan.find("affected-tests:").expect(&plan), "{plan}");
    assert!(plan.contains("--fleet-spawnd-prebuilt"), "{plan}");
}

/// Both previous and newly selected pytest steps must use the checkout's built policy.
#[test]
fn previous_pytest_uses_the_built_policy_with_or_without_a_new_pytest_step() {
    use pg_worker_core::executable_test_support::write_script;

    let fixture = Fixture::new();
    let root = fixture.root();
    let base = git(root, &["rev-parse", "HEAD"]);
    let bin = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.join("rust/plangraph-cli/src")).unwrap();
    fs::write(root.join("rust/plangraph-cli/src/keeper_policy.rs"), "").unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(root.join("tests/test_fleet_snapshot.py"), "").unwrap();
    let python = write_script(
        bin.path(),
        "python3",
        r#"#!/bin/sh
case "$1" in
    -I) exit 0;;
    tools/ci_select.py) printf 'pytest=%s\n' "$FIXTURE_FRESH"; exit 0;;
    tools/affected_tests.py)
        case " $* " in
            *" --run "*) label=fresh;;
            *) printf '%s\n' '{"tests":["test_example.py"]}'; exit 0;;
        esac;;
    -m) label=replay;;
    *) exit 0;;
esac
built="$CARGO_TARGET_DIR/debug/plangraph"
test "$PG_KEEPER_POLICY_BIN" = "$built" || exit 7
test "$PLANGRAPH_BIN" = "$built" || exit 8
test "$(cat "$built")" = "checkout policy" || exit 9
printf '%s\n' "$label" >> order
if [ "$label" = replay ]; then
    case " $* " in *" test_example.py::test_example "*) ;; *) exit 10;; esac
    printf '%s\n' 'PASSED test_example.py::test_example'
fi
"#,
    );
    write_script(
        bin.path(),
        "cargo",
        r#"#!/bin/sh
test "$1" = build || exit 0
mkdir -p "$CARGO_TARGET_DIR/debug"
printf '%s\n' "checkout policy" > "$CARGO_TARGET_DIR/debug/plangraph"
printf 'build\n' >> order
"#,
    );
    let path = std::env::join_paths(
        std::iter::once(bin.path().to_owned())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    for (fresh, expected) in [
        ("true", "build\nreplay\nfresh\n"),
        ("false", "build\nreplay\n"),
    ] {
        fs::write(root.join("order"), "").unwrap();
        let output = fast_checks_with_fixture_target(&bin.path().join("target"))
            .current_dir(root)
            .args(["fast-checks", "--base", &base])
            .env("PATH", &path)
            .env("PLANGRAPH_PYTHON", &python)
            .env("PLANGRAPH_STATE_DIR", bin.path().join("state"))
            .env("PLANGRAPH_BIN", "ambient-policy")
            .env("PG_KEEPER_POLICY_BIN", "ambient-policy")
            .env(
                "PG_FAST_CHECK_PREVIOUS_RED",
                r#"["pytest test_example.py::test_example"]"#,
            )
            .env("FIXTURE_FRESH", fresh)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(root.join("order")).unwrap(), expected);
    }
}
