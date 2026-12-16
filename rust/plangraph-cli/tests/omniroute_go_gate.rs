use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

/// A successful exit alone gives no proof that the Windows verifier ran.
#[test]
fn powershell_go_gate_requires_interpreter_output() {
    let gate = include_str!("../../../deploy/omniroute/lib/invoke-go-gate.ps1");
    assert!(gate.contains("Get-Command plangraph -CommandType Application"));
    assert!(gate.contains("$outLines.Count -ne 1 -or $outLines[0] -cne $expected"));
}

fn verify(root: &Path, reference: &str, offline: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    cmd.args(["omniroute-go", "verify-ref", "--ref", reference, "--root"])
        .arg(root)
        .env_remove("AUTOOS_DECISIONS_LOG")
        .env_remove("AUTOOS_WORKERS_DIR")
        .env("AUTOOS_ROUTING_DIR", root);
    if offline {
        cmd.arg("--offline");
    }
    cmd.output().unwrap()
}

#[test]
fn run_references_must_be_single_safe_path_components() {
    let dir = tempfile::tempdir().unwrap();
    for reference in [
        "20261216-123456-other/record",
        "20261216-123456-other\\record",
        "D-44\n",
    ] {
        for offline in [false, true] {
            let output = verify(dir.path(), reference, offline);
            assert_eq!(output.status.code(), Some(2), "{reference}");
            assert!(output.stdout.is_empty());
        }
    }
}

#[test]
fn proof_requires_an_exact_artefact_or_explicit_offline_choice() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("DECISIONS.md"), "## D-420 and D-7\n").unwrap();
    fs::write(root.join("QUESTIONS.md"), "- OS-99\n").unwrap();
    fs::create_dir_all(root.join("logs/workers")).unwrap();
    fs::write(root.join("logs/workers/20261216-123456-judge.json"), "{}").unwrap();
    fs::create_dir_all(root.join("logs/agents/20261216-123456-other")).unwrap();
    for reference in [
        "D-7",
        "OS-99",
        "20261216-123456-judge",
        "20261216-123456-other",
    ] {
        let output = verify(root, reference, false);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"GO-VERIFIED\n");
    }
    let missing = verify(root, "D-42", false);
    assert_eq!(missing.status.code(), Some(2));
    assert!(missing.stdout.is_empty());
    let offline = verify(root, "D-42", true);
    assert!(offline.status.success());
    assert_eq!(offline.stdout, b"GO-OFFLINE: D-42 unverified\n");
}
