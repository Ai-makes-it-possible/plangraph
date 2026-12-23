use super::sandbox::{Sandbox, REMOTE, SID};
use serde_json::{json, Value};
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
    let taken = fs::read(card_snap).unwrap();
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
    named_marker(s, handoff_snap, card_snap, &taken, sha);
}

/// The successor step names the marker it checked: the launcher starts from that pair or not
/// at all, although the launch record names another session.
fn named_marker(s: &Sandbox, handoff_snap: &Path, card_snap: &Path, taken: &[u8], sha: &str) {
    let mut saved = s.json("state/launch/review.json");
    saved["session_id"] = json!("00000000-0000-4000-8000-000000000009");
    s.write_json("state/launch/review.json", saved);
    let restart = |hash: &str, extra: &[&str]| {
        s.command()
            .arg("review")
            .arg(s.path("work"))
            .args(["requested-model", "high"])
            .arg(s.path("prompt"))
            .args(["--respawn", "--ready-marker", hash])
            .args(extra)
            .env("AUTOOS_CTX_STATE", s.path("guard"))
            .output()
            .unwrap()
    };
    for (hash, why) in [
        (sha, "ready pair of review refused"),
        ("0000", "no ready marker has the hash 0000"),
    ] {
        let out = restart(hash, &[]);
        assert!(!out.status.success(), "{out:?}");
        assert!(s.normalize(&out.stderr).contains(why), "{out:?}");
        assert!(!s.path("child.json").exists());
    }
    fs::write(card_snap, taken).unwrap();
    let out = restart(sha, &[]);
    assert!(out.status.success(), "{}", s.normalize(&out.stderr));
    let child = s.json("child.json");
    let prompt = child["argv"].as_array().unwrap().last().unwrap();
    assert!(
        prompt.as_str().unwrap().starts_with(&format!(
            "Restart from handoff {}.",
            fs::canonicalize(handoff_snap).unwrap().display()
        )),
        "{prompt}"
    );
    // The marker stays here: another computer gets the checked paths and no hash.
    s.hosts(json!([{"name": REMOTE, "ssh": "fixture-hop", "memory_floor_gib": 0}]));
    fs::write(s.path("memory-fixture-hop"), "MemAvailable: 1024 kB\n").unwrap();
    fs::write(s.path("ssh.stdout"), "forwarded\n").unwrap();
    let out = restart(sha, &["--host", REMOTE]);
    assert!(out.status.success(), "{out:?}");
    let argv = s.json("ssh.json")["payload"]["argv"].to_string();
    assert!(
        argv.contains("cur.ready-snapshot.md") && !argv.contains("--ready-marker"),
        "{argv}"
    );
}
