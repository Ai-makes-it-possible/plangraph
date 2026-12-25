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

/// The guard finds the released checker by name on PATH, with no data checkout anywhere.
#[cfg(unix)]
#[test]
fn uses_installed_native_checker() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = tempfile::tempdir().unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let installed = dir.join(".local/bin");
    fs::create_dir_all(&installed).unwrap();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_handoff-check"),
        installed.join("handoff-check"),
    )
    .unwrap();
    let handoff = dir.join("handoff.md");
    let template = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["handoff-form", "template"])
        .output()
        .unwrap();
    assert!(template.status.success(), "{template:?}");
    let template = String::from_utf8(template.stdout).unwrap();
    assert!(plangraph_cli::handoff_form::check_text(&template).is_empty());
    fs::write(&handoff, template).unwrap();
    let marker = dir.join("state/autoos/ctx-guard/fixture.ready.json");
    let ready = || {
        test_python::command()
            .arg(repo.join("tools/hooks/context_guard.py"))
            .arg("ready")
            .arg(&handoff)
            .current_dir(&dir)
            .env("PATH", &installed)
            .env("HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("CLAUDE_CODE_SESSION_ID", "fixture")
            .env("AUTOOS_READY_KICK", "0")
            .env_remove("AUTOOS_HANDOFF_CHECK")
            .env_remove("AUTOOS_HANDOFF_FORM_CHECK")
            .env_remove("ROUTING_STATE_DIR")
            .env_remove("PLANGRAPH_SPAWN_STATE")
            .output()
            .unwrap()
    };

    fs::write(dir.join("handoff.card.md"), "# worker card\n").unwrap();
    let refused = ready();
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("line 1 must be"), "{stderr}");
    assert!(!marker.exists());

    let headings: String = plangraph_cli::handoff_check::HEADINGS
        .iter()
        .map(|heading| format!("## {heading}\n- none\n"))
        .collect();
    let card = format!("# L1 card · worker-0001 · 2026-12-20T10:00Z\n{headings}");
    fs::write(dir.join("handoff.card.md"), card).unwrap();
    let passed = ready();
    assert!(
        passed.status.success(),
        "{}",
        String::from_utf8_lossy(&passed.stderr)
    );
    let ready: serde_json::Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    assert_eq!(ready["v"], 2, "{ready}");
}
