#[path = "../../test_support/python.rs"]
mod test_python;

use std::{fs, path::Path, process::Command};

/// Run the ready hook with a checkout-generated handoff and an isolated tool path.
#[test]
fn ready_fixture_uses_the_checkout_template_without_a_host_plangraph() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = tempfile::tempdir().unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let handoff = dir.join("handoff.md");
    let template = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["handoff-form", "template"])
        .output()
        .unwrap();
    assert!(template.status.success(), "{template:?}");
    let template = String::from_utf8(template.stdout)
        .unwrap()
        .replace('\n', "\r\n");
    assert!(template.contains("\r\n"));
    assert!(plangraph_cli::handoff_form::check_text(&template).is_empty());
    fs::write(&handoff, template).unwrap();
    fs::write(dir.join("handoff.card.md"), "# worker card\n").unwrap();

    #[cfg(windows)]
    let checker = {
        let checker = dir.join("handoff-check.cmd");
        fs::write(&checker, "@exit /b 0\r\n").unwrap();
        checker
    };
    #[cfg(not(windows))]
    let checker = Path::new("/bin/true");

    let output = test_python::command()
        .arg(repo.join("tools/hooks/context_guard.py"))
        .arg("ready")
        .arg(&handoff)
        .current_dir(&dir)
        .env("PATH", &dir)
        .env("HOME", &dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("CLAUDE_CODE_SESSION_ID", "fixture")
        .env("AUTOOS_READY_KICK", "0")
        .env("AUTOOS_HANDOFF_CHECK", checker)
        .env_remove("AUTOOS_HANDOFF_FORM_CHECK")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(dir
        .join("state/autoos/ctx-guard/fixture.ready.json")
        .is_file());
}

/// The guard finds the installed checker on PATH with no router data checkout: a refused card
/// leaves no marker, a passing one writes it.
#[cfg(unix)]
#[test]
fn the_ready_step_uses_the_installed_native_checker() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = tempfile::tempdir().unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_handoff-check"),
        bin.join("handoff-check"),
    )
    .unwrap();
    let handoff = dir.join("handoff.md");
    fs::write(&handoff, plangraph_cli_template()).unwrap();
    let ready = || {
        test_python::command()
            .arg(repo.join("tools/hooks/context_guard.py"))
            .arg("ready")
            .arg(&handoff)
            .current_dir(&dir)
            .env("PATH", &bin)
            .env("HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("ROUTING_STATE_DIR", dir.join("routing"))
            .env("CLAUDE_CODE_SESSION_ID", "fixture")
            .env("AUTOOS_READY_KICK", "0")
            .env_remove("AUTOOS_HANDOFF_CHECK")
            .env_remove("AUTOOS_HANDOFF_FORM_CHECK")
            .output()
            .unwrap()
    };
    let marker = dir.join("state/autoos/ctx-guard/fixture.ready.json");

    fs::write(dir.join("handoff.card.md"), "# worker card\n").unwrap();
    let refused = ready();
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{stderr}");
    assert!(stderr.contains("missing heading \"## Goal\""), "{stderr}");
    assert!(!marker.exists());

    fs::write(
        dir.join("handoff.card.md"),
        "# L1 card · build-L1-0002 · 2026-10-31T05:10Z\n## Goal\n- x\n## Keeper\n- none\n## Done\n- none\n## In flight\n- none\n## Planned\n- none\n## Open\n- none\n## Traps\n- none\n## Drill-down\n- none\n",
    )
    .unwrap();
    let accepted = ready();
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    let record: serde_json::Value = serde_json::from_slice(&fs::read(marker).unwrap()).unwrap();
    assert_eq!(record["v"], 2, "{record}");
    assert!(record["card_sha256"].is_string(), "{record}");
}

#[cfg(unix)]
fn plangraph_cli_template() -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["handoff-form", "template"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output.stdout
}
