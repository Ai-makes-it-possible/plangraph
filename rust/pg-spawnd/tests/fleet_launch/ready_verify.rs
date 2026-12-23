use super::sandbox::{Sandbox, SID};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

/// The watchdog's check answers with the snapshot pair and the marker's hash, and a
/// restart starts nothing once one snapshot no longer matches.
pub fn check(s: &Sandbox, dir: &Path, handoff_snap: &Path, card_snap: &Path) {
    let marker = s.path(&format!("guard/{SID}.ready.json"));
    let verify = || {
        Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .args(["session-lifecycle", "ready-verify", "--marker"])
            .arg(&marker)
            .arg("--json")
            .output()
            .unwrap()
    };
    let out = verify();
    assert!(out.status.success(), "{out:?}");
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    let real = |path: &Path| serde_json::json!(fs::canonicalize(path).unwrap());
    assert_eq!(answer["handoff"], real(handoff_snap), "{answer}");
    assert_eq!(answer["card"], real(card_snap), "{answer}");
    assert_eq!(
        answer["late_notes"],
        real(&dir.join("cur.late-notes.md")),
        "{answer}"
    );
    let notes = fs::read_to_string(dir.join("cur.late-notes.md")).unwrap();
    let sha = answer["ready_marker_sha256"].as_str().unwrap();
    assert!(
        notes.starts_with(&format!("ready_marker_sha256: {sha}\n\n")),
        "{notes}"
    );
    // The originals still match what `ready` saw: the snapshot alone decides.
    fs::write(dir.join("cur.card.md"), fs::read(card_snap).unwrap()).unwrap();
    fs::write(card_snap, "# review card \u{b7} review-0001 \u{b7} 2026-11").unwrap();
    let out = verify();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    fs::remove_file(s.path("child.json")).unwrap();
    let out = s
        .command()
        .arg("review")
        .arg(s.path("work"))
        .args(["requested-model", "high"])
        .arg(s.path("prompt"))
        .arg("--respawn")
        .env("AUTOOS_CTX_STATE", s.path("guard"))
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(
        s.normalize(&out.stderr)
            .contains("ready pair of review refused"),
        "{out:?}"
    );
    assert!(!s.path("child.json").exists());
}
