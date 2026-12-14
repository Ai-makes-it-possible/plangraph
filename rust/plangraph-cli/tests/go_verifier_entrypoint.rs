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

/// Read a whole decisions document through one CLI invocation.
#[test]
fn go_statement_cli_batches_decisions_by_id() {
    let head = "ABCDEF0123456789ABCDEF0123456789ABCDEF01";
    let document = format!(
        "| ID | Project | Decision |\n\
         | D-001 | demo | (~18:3xZ, date -u) GO demo PR #12; GO-HEAD {head}; GO-KEYS [demo:A, demo:B] |\n\
         | D-2 | demo | RULINGS (1) NO GO (2) GO abcdef12 |\n\
         | D-3 | demo | RULINGS (1) GO #12 (2) GO #13 |\n\
         | D-4 | demo | GO #12 |\n\
         | D-004 | demo | NO GO |\n\
         ```markdown\n| D-5 | demo | GO #12 |\n```\n\
         | D-6 | demo | GO #12; GO-HEAD {head}; Batch 4, part head abcdef12, keys [demo:A]; GO-KEYS [demo:A, broken] |\n\
         | D-7 | demo | GO #12; GO-HEAD {head}; GO-HEAD {head} |\n\
         | D-8 | demo | (18:3xZ, date -u 18:30Z) GO #12 |\n"
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["go-statement", "--document"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(document.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let rows: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        rows,
        serde_json::json!({
            "D-1": {
                "statement": format!("GO demo PR #12; GO-HEAD {head}; GO-KEYS [demo:A, demo:B]"),
                "prefix": "(~18:3xZ, date -u)",
                "keys": ["demo:A", "demo:B"],
                "pr": 12,
                "pr_project": "demo",
                "head": head.to_lowercase(),
            },
            "D-2": {
                "statement": "GO abcdef12", "prefix": null, "keys": null,
                "pr": null, "pr_project": null, "head": null,
            },
            "D-6": {
                "statement": format!("GO #12; GO-HEAD {head}; Batch 4, part head abcdef12, keys [demo:A]; GO-KEYS [demo:A, broken]"),
                "prefix": null, "keys": [], "pr": 12, "pr_project": null,
                "head": head.to_lowercase(),
            },
            "D-7": {
                "statement": format!("GO #12; GO-HEAD {head}; GO-HEAD {head}"),
                "prefix": null, "keys": null, "pr": 12, "pr_project": null, "head": null,
            },
        })
    );
}
