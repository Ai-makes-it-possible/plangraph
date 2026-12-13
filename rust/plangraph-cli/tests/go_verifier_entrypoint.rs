use std::{
    env, fs,
    io::Write,
    process::{Command, Stdio},
};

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
