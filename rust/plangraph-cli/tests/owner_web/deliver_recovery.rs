use super::{line, Sent, KEY};
use serde_json::Value;
use std::fs;

/// Whether delivery has finalized the fixture answer in the current folder.
fn was_sent(sent: &Sent) -> bool {
    let record = fs::read(sent.folder.join("owner-web.sent.json")).unwrap();
    let record: Value = serde_json::from_slice(&record).unwrap();
    record["sent"].get(KEY).is_some()
}

/// A running first wait and events queued before a first wait both reach the asker.
#[test]
fn a_first_time_waiter_gets_the_answer_directly() {
    for waiting in [false, true]
        .into_iter()
        .filter(|waiting| !waiting || cfg!(target_os = "linux"))
    {
        let sent = Sent::new();
        fs::remove_file(sent.folder.join("writer.seen")).unwrap();
        sent.listen("overseer");
        let wait = if waiting {
            let lock = fs::File::create(sent.folder.join("writer.lock")).unwrap();
            lock.try_lock().unwrap();
            Some(lock)
        } else {
            fs::write(sent.folder.join("writer.events"), "00:00 run completed\n").unwrap();
            None
        };
        sent.block();
        let seq = sent.save(1, KEY, &["a"], 0);
        sent.tick(6);
        sent.tick(7);
        let mut expected = Vec::new();
        if !waiting {
            expected.push("run completed".to_owned());
        }
        expected.push(line(KEY, seq));
        assert_eq!(sent.lines("writer.events"), expected);
        assert_eq!(sent.lines("writer.urgent"), [line(KEY, seq)]);
        assert!(!sent.folder.join("overseer.events").exists());
        drop(wait);
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["pass", "wait", "--dir"])
            .arg(&sent.folder)
            .arg("writer")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8(output.stdout)
            .unwrap()
            .contains(&line(KEY, seq)));
        assert!(!sent.folder.join("writer.urgent").exists());
    }
}

/// An already-due fallback stays pending until the overseer registers and is told once.
#[test]
fn a_due_notice_retries_after_the_overseer_registers() {
    let sent = Sent::new();
    sent.web.keeper().items.get_mut(KEY).unwrap()["owner"] = "elsewhere-2".into();
    let lock = fs::File::create(sent.folder.join("overseer.lock")).unwrap();
    lock.try_lock().unwrap();
    drop(lock);
    fs::write(sent.folder.join("overseer.seen"), "-1\n").unwrap();
    let seq = sent.save(1, KEY, &["a"], 0);
    sent.tick(6);
    assert!(!sent.folder.join("overseer.events").exists());
    assert!(!was_sent(&sent));
    sent.listen("overseer");
    sent.tick(7);
    sent.tick(8);
    let expected = line(KEY, seq).replace(
        ": read",
        ": no registered pass listener for elsewhere in this folder; read",
    );
    assert_eq!(sent.lines("overseer.events"), [expected]);
    assert!(!sent.folder.join("elsewhere.events").exists());
    assert!(was_sent(&sent));
}

/// A failed append to a known asker is retried there even when the overseer is ready.
#[test]
fn a_destination_write_failure_does_not_reroute_the_answer() {
    for failed in ["writer.events", "writer.events.plangraph-lock"] {
        let sent = Sent::new();
        sent.listen("overseer");
        let obstruction = sent.folder.join(failed);
        fs::create_dir(&obstruction).unwrap();
        let seq = sent.save(1, KEY, &["a"], 0);
        sent.tick(6);
        assert!(!sent.folder.join("overseer.events").exists(), "{failed}");
        assert!(!was_sent(&sent), "{failed}");
        fs::remove_dir(obstruction).unwrap();
        sent.tick(7);
        sent.tick(8);
        assert_eq!(sent.lines("writer.events"), [line(KEY, seq)], "{failed}");
        assert!(!sent.folder.join("overseer.events").exists(), "{failed}");
        assert!(was_sent(&sent), "{failed}");
    }
}

/// Restarting on a fresh pass folder retains the cutoff for answers due in the old one.
#[test]
fn correcting_the_pass_folder_keeps_due_notices() {
    let mut sent = Sent::new();
    fs::remove_file(sent.folder.join("writer.seen")).unwrap();
    let seq = sent.save(1, KEY, &["a"], 0);
    sent.tick(6);
    assert!(!sent.folder.join("writer.events").exists());
    assert!(!sent.folder.join("overseer.events").exists());
    assert!(!was_sent(&sent));
    sent.folder = sent.web.dir.path().join("corrected-pass");
    fs::create_dir(&sent.folder).unwrap();
    sent.listen("writer");
    assert!(!sent.folder.join("owner-web.sent.json").exists());
    sent.tick(7);
    sent.tick(8);
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
    assert!(was_sent(&sent));
}
