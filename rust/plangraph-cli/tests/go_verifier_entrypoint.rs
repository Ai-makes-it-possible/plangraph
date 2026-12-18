use std::{
    env, fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn fleet_helper_configures_the_built_keeper_policy_binary() {
    let action = include_str!("../../../.github/actions/fleet-helper/action.yml");
    assert!(action.contains("test -x \"$dir/plangraph\""));
    assert!(action.contains("PG_KEEPER_POLICY_BIN=$dir/plangraph"));
    assert!(action.contains("PLANGRAPH_BIN=$dir/plangraph"));
}

#[path = "../../test_support/python.rs"]
mod test_python;

/// CI uses the Rust verifier as the sole implementation of landing verification.
#[test]
fn landing_verification_has_one_entrypoint() {
    // Resolve from the crate's working directory when Cargo reuses a shared test binary.
    let root = env::current_dir().unwrap().join("../..");
    let workflow = fs::read_to_string(root.join(".github/workflows/tests.yml")).unwrap();
    assert!(workflow.contains("-- land-train go-verify --evidence"));

    assert!(
        !root
            .join("src/plangraph/prmgmt/decision.py")
            .try_exists()
            .unwrap(),
        "the legacy Python landing verifier still exists"
    );
}

/// The command returns the exact ruling, or JSON null for an ambiguous row.
#[test]
fn go_statement_cli_returns_one_ruling_as_json() {
    for flags in [&[][..], &["--json"][..]] {
        assert_go_statement_json(flags);
    }
}

/// Exercise the keeper caller with a trusted binary, a broken one, and a PATH-only binary.
#[test]
fn keeper_go_statement_fails_closed_when_the_native_parser_is_unavailable() {
    let home = tempfile::tempdir().unwrap();
    let native = std::path::Path::new(env!("CARGO_BIN_EXE_plangraph"));
    let path = std::env::join_paths(std::iter::once(native.parent().unwrap().to_owned()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    for (binary, expected) in [
        (native.to_owned(), "\"GO #12\""),
        (home.path().join("missing"), "null"),
        (std::env::current_exe().unwrap(), "null"),
    ] {
        let answer = test_python::command()
            .args([
                "-c",
                "import json; from plangraph.keeper.store_waiver import _go_statement; print(json.dumps(_go_statement('GO #12')))",
            ])
            .env("HOME", home.path())
            .env("PATH", &path)
            .env("PG_KEEPER_POLICY_BIN", binary)
            .output()
            .unwrap();
        assert!(
            answer.status.success(),
            "{}",
            String::from_utf8_lossy(&answer.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&answer.stdout).trim(), expected);
    }
}

/// A large log of ordinary decisions should only start the parser for possible GO rows.
#[test]
fn keeper_go_statement_only_launches_for_possible_go_rows() {
    let binary = env!("CARGO_BIN_EXE_plangraph");
    let answer = test_python::command()
        .args([
            "-c",
            r#"
import json, subprocess
from unittest.mock import patch
from plangraph.keeper.store_waiver import _go_statement
cells = ['premise changed'] * 7000 + ['GO #7', '(18:30Z) GO #8', 'RULINGS (1) GO #9']
with patch.object(subprocess, 'run', wraps=subprocess.run) as parse:
    rows = list(map(_go_statement, cells))
    print(json.dumps([parse.call_count, [row for row in rows if row is not None]]))
"#,
        ])
        .env("PG_KEEPER_POLICY_BIN", binary)
        .output()
        .unwrap();
    assert!(
        answer.status.success(),
        "{}",
        String::from_utf8_lossy(&answer.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&answer.stdout).unwrap(),
        serde_json::json!([3, ["GO #7", "GO #8", "GO #9"]])
    );
}

/// Exercise the keeper invocation and the explicit JSON flag against the same cases.
fn assert_go_statement_json(flags: &[&str]) {
    for (input, expected) in [
        ("(~18:3xZ, date -u) GO #12\n", Some("GO #12\n")),
        ("RULINGS (1) (2) GO #12 (3) NO GO", Some("GO #12")),
        ("RULINGS (1) GO #12 (2) GO #13", None),
        (" GO #12", None),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .arg("go-statement")
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let actual = serde_json::from_slice::<Option<String>>(&output.stdout).unwrap();
        assert_eq!(actual.as_deref(), expected, "{input:?}");
    }
}
