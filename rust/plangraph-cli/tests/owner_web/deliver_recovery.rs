use super::{call, line, Sent, Web, KEY, WORDS};
use serde_json::{json, Value};
use std::fs;

use super::super::support::secret;

#[path = "deliver_repair.rs"]
mod repair;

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
            secret(&sent.folder.join("writer.events"), "00:00 run completed\n");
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
    let _overseer = active(&sent, "overseer");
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

/// The first upgraded round can start in a different folder from the legacy ledger.
#[test]
fn first_upgrade_after_folder_correction_recovers_a_due_answer() {
    let web = super::Web::new();
    let old = web.dir.path().join(".local/state/plangraph/pass");
    fs::create_dir_all(&old).unwrap();
    let folder = web.dir.path().join("corrected-pass");
    fs::create_dir(&folder).unwrap();
    let sent = Sent { web, folder };
    sent.web.keeper().items.get_mut(KEY).unwrap()["owner"] = "writer-3".into();
    sent.listen("writer");
    let now = chrono::Utc::now();
    fs::write(
        old.join("owner-web.sent.json"),
        serde_json::json!({"since": now - chrono::TimeDelta::minutes(2), "sent": {}}).to_string(),
    )
    .unwrap();
    let seq = sent.save(1, KEY, &["a"], 0);
    sent.tick(6);
    sent.tick(7);
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
    assert!(was_sent(&sent));
}

/// Exercise a real active wait without racing a worker process into its poll.
pub(super) fn active(sent: &Sent, role: &str) -> fs::File {
    if !cfg!(target_os = "linux") {
        sent.listen(role);
    }
    hold_lock(sent.folder.join(format!("{role}.lock")))
}

/// Keep the real wait lock for the whole fixture.
fn hold_lock(path: std::path::PathBuf) -> fs::File {
    let lock = fs::File::create(path).unwrap();
    lock.try_lock().unwrap();
    lock
}

/// A custom predecessor survives a later ledger cutoff and keeps prior progress.
#[test]
fn first_upgrade_merges_pending_told_and_taken_with_a_later_ledger() {
    use chrono::{TimeDelta, Utc};
    let web = super::Web::new();
    let old = web.dir.path().join("previous-pass");
    let folder = web.dir.path().join("corrected-pass");
    fs::create_dir(&old).unwrap();
    fs::create_dir(&folder).unwrap();
    let sent = Sent { web, folder };
    sent.listen("writer");
    let now = Utc::now();
    let keys = ["demo:TOLD", "demo:TAKEN", "demo:OLD", "demo:DELIVERED"];
    {
        let mut keeper = sent.web.keeper();
        let choices = keeper.items[KEY]["choices"].clone();
        for key in keys {
            keeper.item(key, "question", choices.clone());
        }
        keeper.items.get_mut(KEY).unwrap()["owner"] = "writer-3".into();
    }
    let seq = sent.save(1, KEY, &["a"], 0);
    let told = sent.save(2, keys[0], &["a"], 0);
    let taken = sent.save(3, keys[1], &["a"], 0);
    let historical = sent.save(4, keys[2], &["a"], 0);
    let delivered = sent.save(5, keys[3], &["a"], 0);
    sent.web
        .keeper()
        .rows
        .iter_mut()
        .find(|row| row["seq"] == historical)
        .unwrap()["body"]["at"] = json!(now - TimeDelta::hours(2));
    let old_entry = |seq, to, told, taken| {
        json!({
            "seq": seq, "to": to, "line": 1, "at": now, "told": told, "taken": taken
        })
    };
    let ledger = "owner-web.sent.json";
    secret(
        &old.join("writer.events"),
        &format!("00:00 {}\n", line(keys[3], delivered)),
    );
    fs::write(old.join("writer.seen"), "0\n").unwrap();
    fs::write(
        old.join(ledger),
        json!({
            "since": now - TimeDelta::minutes(2),
            "sent": {
                (keys[0]): old_entry(told, Some("writer"), true, None),
                (keys[1]): old_entry(taken, Some("writer"), false, Some(now)),
                (keys[3]): old_entry(delivered, Some("writer"), false, None)
            }
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        sent.folder.join(ledger),
        json!({
            "since": now + TimeDelta::minutes(7),
            "sent": { (keys[1]): old_entry(taken, Some("writer"), true, None) }
        })
        .to_string(),
    )
    .unwrap();
    let settings = sent.settings() + &format!("previous_pass_dir = {:?}\n", old);
    sent.delivery(&settings).tick(now + TimeDelta::minutes(8));
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
    fs::write(sent.folder.join("writer.seen"), "1\n").unwrap();
    sent.tick(9);
    let read =
        || serde_json::from_slice::<Value>(&fs::read(sent.folder.join(ledger)).unwrap()).unwrap();
    let record = read();
    assert_eq!(record["sent"][keys[0]]["told"], true);
    assert!(record["sent"][keys[0]]["taken"].is_null());
    assert_eq!(record["sent"][keys[1]]["told"], true);
    assert_eq!(record["sent"][keys[1]]["taken"], json!(now));
    assert!(record["sent"].get(keys[2]).is_none());
    assert!(record["sent"][keys[3]]["taken"].is_null());
    fs::write(old.join("writer.seen"), "1\n").unwrap();
    sent.tick(10);
    assert!(!read()["sent"][keys[3]]["taken"].is_null());
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
}

/// Independent state failure leaves delivery available through the existing pass ledger.
#[test]
fn a_writable_ledger_delivers_with_unavailable_independent_state() {
    let web = super::Web::new();
    let parent = web.dir.path().join(".local/state");
    fs::create_dir_all(&parent).unwrap();
    fs::write(parent.join("plangraph"), "fixture obstruction").unwrap();
    let folder = web.dir.path().join("pass");
    fs::create_dir(&folder).unwrap();
    let sent = Sent { web, folder };
    sent.listen("writer");
    sent.web.keeper().items.get_mut(KEY).unwrap()["owner"] = "writer-3".into();
    fs::write(
        sent.folder.join("owner-web.sent.json"),
        serde_json::json!({
            "since": chrono::Utc::now(), "sent": {}
        })
        .to_string(),
    )
    .unwrap();
    let seq = sent.save(1, KEY, &["a"], 0);
    sent.tick(6);
    sent.tick(7);
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
}

/// Retrying a reserved asker does not switch recipients when the first wait ends.
#[cfg(target_os = "linux")]
#[test]
fn an_append_failure_preserves_a_first_waiters_destination_after_restart() {
    let sent = Sent::new();
    fs::remove_file(sent.folder.join("writer.seen")).unwrap();
    let writer = active(&sent, "writer");
    let _overseer = active(&sent, "overseer");
    let obstruction = sent.folder.join("writer.events.plangraph-lock");
    fs::create_dir(&obstruction).unwrap();
    let seq = sent.save(1, KEY, &["a"], 0);
    sent.tick(6);
    assert!(!was_sent(&sent));
    drop(writer);
    fs::remove_dir(obstruction).unwrap();
    sent.tick(7);
    sent.tick(8);
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
    assert!(!sent.folder.join("overseer.events").exists());
}

/// A stale count cannot invite fallback delivery or acknowledge a newly queued line.
#[cfg(target_os = "linux")]
#[test]
fn fallback_waits_for_a_live_overseer_and_a_fresh_acknowledgment() {
    let sent = Sent::new();
    sent.web.keeper().items.get_mut(KEY).unwrap()["owner"] = "operator".into();
    let mark = sent.folder.join("overseer.seen");
    fs::write(&mark, "1\n").unwrap();
    sent.save(1, KEY, &["a"], 0);
    sent.tick(6);
    assert!(!sent.folder.join("overseer.events").exists());
    let overseer = active(&sent, "overseer");
    sent.tick(7);
    assert_eq!(sent.lines("overseer.events").len(), 1);
    drop(overseer);
    let told = || {
        let record = fs::read(sent.folder.join("owner-web.sent.json")).unwrap();
        serde_json::from_slice::<Value>(&record).unwrap()["sent"][KEY]["told"].clone()
    };
    sent.tick(8);
    assert_eq!(told(), false);
    let next = sent.folder.join("new.seen");
    fs::write(&next, "1\n").unwrap();
    fs::rename(next, mark).unwrap();
    sent.tick(9);
    assert_eq!(told(), true);
    assert_eq!(sent.lines("overseer.events").len(), 1);
}

/// Notice readiness has no effect on the durable save or its answer state.
#[test]
fn owner_web_saves_with_each_notice_destination() {
    for (roles, expected) in [
        (
            &[][..],
            &[
                "pass_dir has no waiting or previously seen role",
                "overseer_role is unknown in pass_dir",
            ][..],
        ),
        (
            &["writer"][..],
            &["overseer_role is unknown in pass_dir"][..],
        ),
        (&["writer", "overseer"][..], &[][..]),
    ] {
        let web = Web::new();
        let pass = web.dir.path().join("pass");
        fs::create_dir(&pass).unwrap();
        for role in roles {
            fs::write(pass.join(format!("{role}.seen")), "0\n").unwrap();
        }
        let _wait = roles
            .contains(&"overseer")
            .then(|| hold_lock(pass.join("overseer.lock")));
        let (service, log) = web.notice_instance(&pass);
        let diagnostics: Vec<_> = log
            .lines()
            .filter_map(|line| line.strip_prefix("owner-web: "))
            .collect();
        assert_eq!(diagnostics, expected);
        let req = super::super::support::answer(1, KEY, &["a"], WORDS, 0);
        let (status, reply) = call(&service.socket, &req);
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["sent"], json!({"seq": 1, "state": "saved"}));
        let (status, repeated) = call(&service.socket, &req);
        assert_eq!(status, 200, "{repeated}");
        assert_eq!(repeated["saved"], true);
        assert_eq!(repeated["seq"], 1);
        assert_eq!(web.keeper().posts, 1);
        assert_eq!(web.keeper().rows[0]["body"]["text"], WORDS);
    }
}
