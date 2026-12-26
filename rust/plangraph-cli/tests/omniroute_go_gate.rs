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

/// Build a verifier invocation isolated from the host's source and profile.
fn command(root: &Path, reference: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    cmd.args(["omniroute-go", "verify-ref", "--ref", reference, "--root"])
        .arg(root)
        .env("HOME", root)
        .env("PLANGRAPH_ENV_FILE", root.join("fixture.env"))
        .env_remove("PLANGRAPH_SITE_CONFIG")
        .env_remove("PG_URL")
        .env_remove("PG_TOKEN_FILE")
        .env_remove("AUTOOS_DECISIONS_LOG")
        .env_remove("AUTOOS_WORKERS_DIR")
        .env("AUTOOS_ROUTING_DIR", root);
    cmd
}

/// Run the verification in the fixture environment.
fn verify(root: &Path, reference: &str, offline: bool) -> Output {
    let mut cmd = command(root, reference);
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

/// A matching legacy log cannot satisfy OmniRoute when the configured Keeper is unavailable.
#[test]
fn a_log_override_cannot_satisfy_the_selected_keeper_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let log = root.join("DECISIONS.md");
    let site = root.join("site.toml");
    let token = root.join("token");
    fs::write(&log, "| D-42 | demo | Go ahead. | operator | |\n").unwrap();
    fs::write(&site, "[keeper]\ndecision_source = \"keeper\"\n").unwrap();
    fs::write(&token, "fixture-token").unwrap();
    let output = command(root, "D-42")
        .env("AUTOOS_DECISIONS_LOG", log)
        .env("PLANGRAPH_SITE_CONFIG", site)
        .env("PG_URL", "http://127.0.0.1:0")
        .env("PG_TOKEN_FILE", token)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Keeper decision source"));
}
