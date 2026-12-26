use pg_worker_core::disk_pressure::{record_with, Limits, DESTINATION};
use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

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

/// Route each transition to the live overseer with a delivery ID shared by legacy copies.
#[test]
fn delivers_disk_pressure_transitions_from_the_sampler_outbox() {
    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path();
    let config = state.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("site.toml"),
        "[oversight]\noverseer_role = \"fixture-lead\"\n",
    )
    .unwrap();
    let bin = state.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let resolver = bin.join("fleet-name");
    let env_get = |key: &str| match key {
        "HOME" => Some(state.display().to_string()),
        "PG_HOST_LINK_SENDER" => Some("system".to_owned()),
        _ => None,
    };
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

    let outbox = state.join("watchdog/outbox");
    let events: Vec<_> = fs::read_dir(outbox)
        .unwrap()
        .map(|entry| fs::read(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(events.len(), 3);
    write_executable(&resolver, "#!/bin/sh\nexit 1\n");
    let err = super::route(events[0].as_slice(), &env_get, |_| {
        panic!("pressure alert posted before the overseer was live")
    })
    .unwrap_err();
    assert!(err.to_string().contains("no live session for fixture-lead"));
    write_executable(
        &resolver,
        "#!/bin/sh\n[ \"$1\" = fixture-lead ] && echo fixture-lead-007\n",
    );

    let mut deliveries = BTreeMap::new();
    for bytes in &events {
        let event: Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(event["recipient"], DESTINATION);
        let status = event["status"].as_str().unwrap();
        let host = event["host"].as_str().unwrap();
        let free = if status == "resume" { 20 } else { 4 };
        let mut sent = false;
        super::route(bytes.as_slice(), &env_get, |message| {
            assert_eq!(message["from"], "system");
            assert_eq!(message["to"], "fixture-lead-007");
            assert_eq!(
                message["key"],
                "plangraph:LE-DISK-FILL-RATE-NOT-WATCHED-BUILDS-NOT-HELD-BEFORE-THE-FLOOR"
            );
            assert_ne!(message["msg_id"], event["event_id"]);
            let msg_id = message["msg_id"].as_str().unwrap();
            assert!(deliveries
                .insert(status.to_owned(), msg_id.to_owned())
                .is_none());
            assert_eq!(
                message["body"]["text"],
                format!("Disk build {status} on {host}, device 7, {free} bytes free")
            );
            sent = true;
            Ok(json!({"row": {"msg_id": message["msg_id"]}}))
        })
        .unwrap();
        assert!(sent, "event reached the watchdog fallback: {event}");
    }

    assert_eq!(
        deliveries.keys().map(String::as_str).collect::<Vec<_>>(),
        ["alarm", "hold", "resume"]
    );
    assert_eq!(
        deliveries.values().collect::<BTreeSet<_>>().len(),
        deliveries.len()
    );
    let current: Value = serde_json::from_slice(&events[0]).unwrap();
    let current_id = &deliveries[current["status"].as_str().unwrap()];
    for recipient in ["routing", "attended-impl"] {
        let mut legacy = current.clone();
        legacy["recipient"] = json!(recipient);
        legacy["event_id"] = json!(format!("previous-{recipient}"));
        super::route(legacy.to_string().as_bytes(), &env_get, |message| {
            assert_eq!(message["to"], "fixture-lead-007");
            assert_eq!(message["msg_id"].as_str(), Some(current_id.as_str()));
            Ok(json!({"row": {"msg_id": message["msg_id"]}}))
        })
        .unwrap();
    }
}

/// Keeper deduplicates a lost receipt only when the retry has the same content.
#[test]
fn retries_disk_pressure_after_an_overseer_handover() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path();
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let resolver = bin.join("fleet-name");
    let env_get = |key: &str| match key {
        "HOME" => Some(home.display().to_string()),
        "PG_HOST_LINK_SENDER" => Some("system".to_owned()),
        _ => None,
    };
    let event = json!({
        "kind": "alert", "rule": pg_worker_core::disk_pressure::RULE,
        "host": "fixture", "event_id": "queued-event", "recipient": DESTINATION,
        "item_key": "plangraph:TEST", "down_since": 100, "device": 7,
        "status": "hold", "free_bytes": 4,
    });
    let bytes = serde_json::to_vec(&event).unwrap();
    let mut stored = BTreeMap::new();
    let mut attempt = |session: &str, lose_receipt| {
        write_executable(&resolver, format!("#!/bin/sh\necho {session}\n"));
        super::route(bytes.as_slice(), &env_get, |message| {
            assert_eq!(message["to"], session);
            let id = message["msg_id"].as_str().unwrap().to_owned();
            let existing = stored.entry(id.clone()).or_insert_with(|| message.clone());
            if *existing != message {
                return Err(ureq::Error::StatusCode(409).into());
            }
            if lose_receipt {
                return Err("receipt lost after Keeper committed the alert".into());
            }
            Ok(json!({"row": {"msg_id": id}}))
        })
    };
    assert_eq!(
        attempt("fixture-lead-007", true).unwrap_err().to_string(),
        "receipt lost after Keeper committed the alert"
    );
    attempt("fixture-lead-008", false).unwrap();
    attempt("fixture-lead-008", false).unwrap();
    assert_eq!(stored.len(), 2);
}
