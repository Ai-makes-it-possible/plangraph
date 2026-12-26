use pg_worker_core::disk_pressure::{record_with, Limits, DESTINATION};
use pg_worker_core::executable_test_support::write_executable;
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

/// Route each queued transition once to the live site overseer with its exact ID.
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

    let mut deliveries = std::collections::BTreeSet::new();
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
            assert!(deliveries.insert(status.to_owned()));
            assert_eq!(
                message["key"],
                "plangraph:LE-DISK-FILL-RATE-NOT-WATCHED-BUILDS-NOT-HELD-BEFORE-THE-FLOOR"
            );
            assert_eq!(message["msg_id"], event["event_id"]);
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
        deliveries,
        ["alarm", "hold", "resume"].map(str::to_owned).into()
    );
    let current: Value = serde_json::from_slice(&events[0]).unwrap();
    for recipient in ["routing", "attended-impl"] {
        let mut legacy = current.clone();
        legacy["recipient"] = json!(recipient);
        legacy["event_id"] = json!(format!("previous-{recipient}"));
        super::route(legacy.to_string().as_bytes(), &env_get, |message| {
            assert_eq!(message["to"], "fixture-lead-007");
            assert_eq!(message["msg_id"], current["event_id"]);
            Ok(json!({"row": {"msg_id": message["msg_id"]}}))
        })
        .unwrap();
    }
}
