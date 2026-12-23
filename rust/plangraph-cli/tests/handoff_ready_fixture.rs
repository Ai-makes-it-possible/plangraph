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
    let ready = || guard_ready(&repo, &dir);
    let marker = dir.join("state/autoos/ctx-guard/fixture.ready.json");

    fs::write(dir.join("handoff.card.md"), "# worker card\n").unwrap();
    let refused = ready();
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{stderr}");
    assert!(stderr.contains("missing heading \"## Goal\""), "{stderr}");
    assert!(!marker.exists());

    fs::write(dir.join("handoff.card.md"), GOOD_CARD).unwrap();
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
const GOOD_CARD: &str = "# L1 card · build-L1-0002 · 2026-10-31T05:10Z\n## Goal\n- x\n## Keeper\n- none\n## Done\n- none\n## In flight\n- none\n## Planned\n- none\n## Open\n- none\n## Traps\n- none\n## Drill-down\n- none\n";

/// The guard's `ready` step for `handoff.md` of `dir`, with the checker of `dir/bin`.
#[cfg(unix)]
fn guard_ready(repo: &Path, dir: &Path) -> std::process::Output {
    test_python::command()
        .arg(repo.join("tools/hooks/context_guard.py"))
        .arg("ready")
        .arg(dir.join("handoff.md"))
        .current_dir(dir)
        .env("PATH", dir.join("bin"))
        .env("HOME", dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("ROUTING_STATE_DIR", dir.join("routing"))
        .env("CLAUDE_CODE_SESSION_ID", "fixture")
        .env("AUTOOS_READY_KICK", "0")
        .env_remove("AUTOOS_CTX_STATE")
        .env_remove("AUTOOS_HANDOFF_CHECK")
        .env_remove("AUTOOS_HANDOFF_FORM_CHECK")
        .output()
        .unwrap()
}

/// From the guard's marker to the successor's page: the late notes of the current `ready`
/// reach `resume-digest`, and only those.
#[cfg(unix)]
#[test]
fn ready_snapshot_pair_replays_through_native_digest() {
    use pg_worker_core::ready_pair::{verify, write_late_notes, Marker};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = tempfile::tempdir().unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    fs::create_dir_all(dir.join("bin")).unwrap();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_handoff-check"),
        dir.join("bin/handoff-check"),
    )
    .unwrap();
    let handoff = dir.join("handoff.md");
    let original = String::from_utf8(plangraph_cli_template()).unwrap();
    let ready = |handoff_text: &str| {
        fs::write(&handoff, handoff_text).unwrap();
        fs::write(dir.join("handoff.card.md"), GOOD_CARD).unwrap();
        let out = guard_ready(&repo, &dir);
        assert!(out.status.success(), "{out:?}");
        Marker::read(&dir.join("state/autoos/ctx-guard/fixture.ready.json")).unwrap()
    };
    let marker = ready(&original);
    let pair = verify(&marker.doc).unwrap();
    assert!(pair.snapshot);
    fs::create_dir_all(dir.join("routing/launch")).unwrap();
    fs::write(
        dir.join("routing/launch/L1.json"),
        serde_json::json!({"handoff": pair.handoff, "cwd": dir}).to_string(),
    )
    .unwrap();
    let digest = || {
        let out = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["resume-digest", "--role", "L1", "--tree"])
            .arg(&dir)
            .env("HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("ROUTING_STATE_DIR", dir.join("routing"))
            .env("CLAUDE_CONFIG_DIR", dir.join("claude"))
            .env_remove("AUTOOS_CTX_STATE")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    // A write that fails leaves nothing shown; the retry writes and the page shows it.
    let late = format!("{original}\nEXPIRED lease, roll the release back\n");
    fs::write(&handoff, &late).unwrap();
    let sidecar = dir.join("handoff.late-notes.md");
    fs::create_dir(&sidecar).unwrap();
    assert!(write_late_notes(&marker, &pair).is_err());
    assert!(!digest().contains("== Late notes"));
    fs::remove_dir(&sidecar).unwrap();
    assert_eq!(
        write_late_notes(&marker, &pair).unwrap(),
        Some(sidecar.clone())
    );
    let page = digest();
    assert!(
        page.contains("== Late notes after ready") && page.contains("+ EXPIRED lease"),
        "{page}"
    );
    // Quoted text raises no flag of the page.
    let log = fs::read_to_string(dir.join("state/plangraph/site-commands.jsonl")).unwrap();
    let last: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert!(!last["flags"].to_string().contains("EXPIRED"), "{last}");

    // A snapshot that changed is not to be started from, whatever the sidecar says.
    let kept = fs::read(&pair.handoff).unwrap();
    fs::write(&pair.handoff, "cut").unwrap();
    let page = digest();
    assert!(
        page.contains("not shown, the ready pair does not verify") && !page.contains("lease"),
        "{page}"
    );
    fs::write(&pair.handoff, kept).unwrap();

    // The next `ready` replaces the marker: the earlier notes are out of date.
    let next = ready(&late);
    assert_ne!(next.sha256, marker.sha256);
    assert!(!digest().contains("== Late notes"));

    // A marker of the released form without snapshots needs both originals at their hashes.
    let mut legacy = next.doc.clone();
    for key in ["handoff_snapshot", "card_snapshot"] {
        legacy.as_object_mut().unwrap().remove(key);
    }
    assert!(!verify(&legacy).unwrap().snapshot);
    fs::write(dir.join("handoff.card.md"), "# changed\n").unwrap();
    assert!(verify(&legacy).unwrap_err().contains("card_sha256"));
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
