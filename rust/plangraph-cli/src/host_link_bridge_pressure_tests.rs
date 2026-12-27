use pg_worker_core::disk_pressure::{record_with, Limits};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs};

/// The real route keeps old receipts deliverable and names the mount for new hygiene events.
#[test]
fn hygiene_pressure_alert_names_the_mount() {
    let rule = pg_worker_core::host_link::DISK_HYGIENE_ZERO_PROGRESS;
    let mut event = json!({
        "kind": "alert", "rule": rule, "host": "fixture", "event_id": "test-event",
        "recipient": "routing", "item_key": "plangraph:HOST-DISK-HYGIENE",
        "down_since": 100, "device": 12, "end_free_bytes": 8, "floor_bytes": 20,
        "freed_bytes": 0, "kept": []
    });
    for mount in [None, Some("/work drive")] {
        if let Some(mount) = mount {
            event["mount"] = json!(mount);
        }
        super::route(
            serde_json::to_vec(&event).unwrap().as_slice(),
            &|key| (key == "PG_HOST_LINK_SENDER").then(|| "system".into()),
            |message| {
                let summary = message["body"]["text"].as_str().unwrap();
                assert!(summary.contains("device 12"));
                if let Some(mount) = mount {
                    assert!(summary.contains(&format!("mount {mount}")), "{summary}");
                }
                Ok(json!({"row": {"msg_id": message["msg_id"]}}))
            },
        )
        .unwrap();
    }
}

/// Route the sampler's actual hold, alarm and resume events to Keeper with their exact IDs.
#[test]
fn delivers_disk_pressure_transitions_from_the_sampler_outbox() {
    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path();
    let limits = Limits::new(5, 10, 15).unwrap();
    for (at, free) in [(100, 4), (130, 20)] {
        record_with(
            state,
            at,
            BTreeMap::from([(7, free)]),
            limits,
            true,
            |snapshot| snapshot.publish(state),
        )
        .unwrap();
    }

    let mut messages = Vec::new();
    let mut deliveries = std::collections::BTreeSet::new();
    for entry in fs::read_dir(state.join("watchdog/outbox")).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        let event: Value = serde_json::from_slice(&bytes).unwrap();
        let mut sent = false;
        super::route(
            bytes.as_slice(),
            &|key| (key == "PG_HOST_LINK_SENDER").then(|| "system".into()),
            |message| {
                assert_eq!(message["from"], "system");
                assert_eq!(message["to"], event["recipient"]);
                let recipient = message["to"].as_str().unwrap().to_owned();
                let status = event["status"].as_str().unwrap().to_owned();
                assert!(deliveries.insert((recipient, status)));
                assert_eq!(
                    message["key"],
                    "plangraph:LE-DISK-FILL-RATE-NOT-WATCHED-BUILDS-NOT-HELD-BEFORE-THE-FLOOR"
                );
                assert_eq!(message["msg_id"], event["event_id"]);
                messages.push(message["body"]["text"].as_str().unwrap().to_owned());
                sent = true;
                Ok(json!({"row": {"msg_id": message["msg_id"]}}))
            },
        )
        .unwrap();
        assert!(sent, "event reached the watchdog fallback: {event}");
        let status = event["status"].as_str().unwrap();
        let host = event["host"].as_str().unwrap();
        let free = if status == "resume" { 20 } else { 4 };
        assert_eq!(
            messages.last().unwrap(),
            &format!("Disk build {status} on {host}, device 7, {free} bytes free")
        );
    }
    assert_eq!(messages.len(), 6);
    for status in ["hold", "alarm", "resume"] {
        for recipient in ["routing", "attended-impl"] {
            assert!(deliveries.contains(&(recipient.to_owned(), status.to_owned())));
        }
    }
}

/// Stopped-build alarms reach Keeper through the disk pressure bridge.
#[test]
fn delivers_the_stopped_build_alarm() {
    let event = json!({
        "kind": "alert", "rule": pg_worker_core::disk_pressure::STOPPED_BUILD_RULE,
        "host": "fixture", "event_id": "stopped-build-fixture",
        "recipient": "attended-impl", "item_key": "plangraph:HYGIENE-COUNTS-HAND-WRITER-CLONES",
        "down_since": 100, "device": 0, "status": "alarm",
    });
    super::route(
        serde_json::to_vec(&event).unwrap().as_slice(),
        &|key| (key == "PG_HOST_LINK_SENDER").then(|| "system".into()),
        |message| {
            assert_eq!(message["to"], "attended-impl");
            assert_eq!(
                message["body"]["text"],
                "Builds stopped for more than 10 minutes on fixture"
            );
            Ok(json!({"row": {"msg_id": message["msg_id"]}}))
        },
    )
    .unwrap();
}
