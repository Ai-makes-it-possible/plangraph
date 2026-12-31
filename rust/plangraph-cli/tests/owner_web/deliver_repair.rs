use super::{active, line, was_sent, Sent, Web, KEY};
use crate::support::secret;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;

/// Unsafe queues get no answer or urgent copy, even when the destination is known.
#[test]
fn an_unsafe_notice_queue_is_left_untouched_and_retried() {
    for (role, fallback, linked) in [
        ("writer", false, false),
        ("overseer", true, false),
        ("overseer", true, true),
    ] {
        let sent = Sent::new();
        let _overseer = active(&sent, "overseer");
        if fallback {
            sent.web.keeper().items.get_mut(KEY).unwrap()["owner"] = "operator".into();
        }
        sent.block();
        let queue = sent.folder.join(format!("{role}.events"));
        let other = sent.folder.join("other-file");
        let initial = "00:00 fixture line\n";
        secret(&queue, initial);
        if linked {
            fs::hard_link(&queue, &other).unwrap();
        } else {
            fs::set_permissions(&queue, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let mode = fs::metadata(&queue).unwrap().permissions().mode();
        let seq = sent.save(1, KEY, &["a"], 0);
        sent.tick(6);
        assert_eq!(fs::read_to_string(&queue).unwrap(), initial);
        assert_eq!(fs::metadata(&queue).unwrap().permissions().mode(), mode);
        assert!(!sent.folder.join(format!("{role}.urgent")).exists());
        assert!(!was_sent(&sent));
        fs::remove_file(&queue).unwrap();
        sent.tick(7);
        sent.tick(8);
        let expected = if fallback {
            no_asker_line(seq)
        } else {
            line(KEY, seq)
        };
        assert_eq!(
            sent.lines(&format!("{role}.events")).as_slice(),
            std::slice::from_ref(&expected)
        );
        assert_eq!(sent.lines(&format!("{role}.urgent")), [expected]);
        if linked {
            assert_eq!(fs::read_to_string(other).unwrap(), initial);
        }
    }
}

fn no_asker_line(seq: i64) -> String {
    line(KEY, seq).replace(
        ": read",
        ": not delivered, the item names no asking session; read",
    )
}

/// Old ledgers could mark a fallback told before any listener saw it.
#[test]
fn first_upgrade_retries_a_legacy_fallback_without_receipt() {
    let web = Web::new();
    let old = web.dir.path().join(".local/state/plangraph/pass");
    fs::create_dir_all(&old).unwrap();
    let folder = web.dir.path().join("corrected-pass");
    fs::create_dir(&folder).unwrap();
    let sent = Sent { web, folder };
    sent.web.keeper().items.get_mut(KEY).unwrap()["owner"] = "operator".into();
    let now = chrono::Utc::now();
    let seq = sent.save(1, KEY, &["a"], 0);
    let notice = no_asker_line(seq);
    secret(&old.join("overseer.events"), &format!("00:00 {notice}\n"));
    fs::write(
        old.join("owner-web.sent.json"),
        json!({
            "since": now + chrono::TimeDelta::minutes(7),
            "sent": { (KEY): {
                "seq": seq, "to": null, "line": 1, "at": now, "told": true, "taken": null
            }}
        })
        .to_string(),
    )
    .unwrap();
    sent.tick(8);
    assert!(!sent.folder.join("overseer.events").exists());
    let _overseer = active(&sent, "overseer");
    sent.tick(9);
    sent.tick(10);
    assert_eq!(sent.lines("overseer.events"), [notice]);
}

/// A reservation can outlast both the configured role and its original folder.
#[test]
fn a_pending_fallback_follows_the_configured_overseer() {
    for move_folder in [false, true] {
        let mut sent = Sent::new();
        sent.web.keeper().items.get_mut(KEY).unwrap()["owner"] = "operator".into();
        let overseer = active(&sent, "overseer");
        let old = sent.folder.clone();
        let obstruction = old.join("overseer.events.plangraph-lock");
        fs::create_dir(&obstruction).unwrap();
        let seq = sent.save(1, KEY, &["a"], 0);
        sent.tick(6);
        assert!(!was_sent(&sent));
        let record: Value =
            serde_json::from_slice(&fs::read(old.join("owner-web.sent.json")).unwrap()).unwrap();
        assert_eq!(record["pending"][KEY]["role"], "overseer");
        drop(overseer);
        if move_folder {
            sent.folder = sent.web.dir.path().join("corrected-pass");
            fs::create_dir(&sent.folder).unwrap();
        }
        let _lead = active(&sent, "lead");
        let delivery = sent.delivery(&(sent.settings() + "overseer_role = \"lead\"\n"));
        for minutes in [7, 8] {
            delivery.tick(chrono::Utc::now() + chrono::TimeDelta::minutes(minutes));
        }
        assert_eq!(sent.lines("lead.events"), [no_asker_line(seq)]);
        assert!(!old.join("overseer.events").exists());
    }
}

/// After a folder switch, a fresh receipt in the original queue still counts.
#[test]
fn a_queued_fallback_moves_only_without_acknowledgment() {
    for acknowledged in [false, true] {
        let mut sent = Sent::new();
        sent.web.keeper().items.get_mut(KEY).unwrap()["owner"] = "operator".into();
        let overseer = active(&sent, "overseer");
        let old = sent.folder.clone();
        let seq = sent.save(1, KEY, &["a"], 0);
        sent.tick(6);
        assert_eq!(sent.lines("overseer.events"), [no_asker_line(seq)]);
        drop(overseer);
        if acknowledged {
            let mark = old.join("new.seen");
            fs::write(&mark, "1\n").unwrap();
            fs::rename(mark, old.join("overseer.seen")).unwrap();
        }

        sent.folder = sent.web.dir.path().join("corrected-pass");
        fs::create_dir(&sent.folder).unwrap();
        let _lead = active(&sent, "lead");
        let delivery = sent.delivery(&(sent.settings() + "overseer_role = \"lead\"\n"));
        for minutes in [7, 8] {
            delivery.tick(chrono::Utc::now() + chrono::TimeDelta::minutes(minutes));
        }
        if acknowledged {
            assert!(!sent.folder.join("lead.events").exists());
        } else {
            assert_eq!(sent.lines("lead.events"), [no_asker_line(seq)]);
        }
        assert_eq!(
            fs::read_to_string(old.join("overseer.events"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
}
