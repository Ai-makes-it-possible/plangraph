use super::*;

/// The publisher reports source failure even when there are no remote rows to show.
#[test]
fn the_owner_projection_failure_names_the_file_and_reason() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("run-lifecycle");
    fs::create_dir(&folder).unwrap();
    let env = publisher_env(root.path());
    let words = fixture_words(root.path(), "");
    let mut files = Files::new();
    for (bytes, reason) in [
        (None, "missing"),
        (Some("broken JSON"), "unreadable"),
        (Some("{}"), "unreadable"),
        (
            Some(r#"{"hosts":{},"error":"error reading poll"}"#),
            "did not finish",
        ),
        (
            Some(r#"{"hosts":{"fixture-node":{"runs":{}}}}"#),
            "did not finish",
        ),
        (
            Some(r#"{"hosts":{"fixture-node":{"runs":{},"current_at":1798279100}}}"#),
            "stale",
        ),
    ] {
        if let Some(bytes) = bytes {
            fs::write(folder.join("owner-projection.json"), bytes).unwrap();
        }
        publish(&mut files, &env, REPO, AT, &words);
        let output: Value = serde_json::from_slice(&files[FILE]).unwrap();
        let diagnostic = output["reason"].as_str().unwrap();
        assert!(diagnostic.contains("owner-projection.json"), "{diagnostic}");
        assert!(diagnostic.contains(reason), "{diagnostic}");
    }
}

#[test]
fn an_unreadable_run_record_leaves_a_visible_source_fault() {
    let root = tempfile::tempdir().unwrap();
    pick_receipt(root.path());
    fs::write(root.path().join("runs/run-fixture/record.json"), "{").unwrap();
    let env = publisher_env(root.path());
    let words = fixture_words(root.path(), "");
    let mut files = Files::new();
    publish(&mut files, &env, REPO, AT, &words);
    let output: Value = serde_json::from_slice(&files[FILE]).unwrap();
    assert!(output["reason"].as_str().unwrap().contains("record.json"));
}

#[test]
fn a_lost_private_word_list_removes_already_assembled_settings() {
    let root = tempfile::tempdir().unwrap();
    let env = publisher_env(root.path());
    let mut files = Files::from([(crate::settings_page::NAME.into(), b"{}".to_vec())]);
    add(root.path(), &env, REPO, &mut files).unwrap();
    assert!(!files.contains_key(crate::settings_page::NAME));
}

#[test]
fn an_unsafe_waiting_reason_leaves_a_safe_explanation() {
    let root = tempfile::tempdir().unwrap();
    let words = fixture_words(root.path(), "");
    for reason in [
        "/fixture/path".into(),
        "line\nbreak".into(),
        "x".repeat(1025),
    ] {
        let mut row = broken(&[]);
        row.steps[3].state = Status::Waiting;
        row.steps[3].reason = Some(reason);
        let output: Value =
            serde_json::from_slice(&data(vec![row], &plan(), &Value::Null, &words, AT, None))
                .unwrap();
        assert_eq!(
            output["batches"][0]["steps"][3]["reason"],
            "The recorded reason was withheld."
        );
    }
}

/// Local aliases keep their receipts, and unmatched runs keep their identity without untrusted proof.
#[test]
fn local_names_resolve_and_unmatched_writers_are_reported() {
    use pg_worker_core::run::chain_record::{write, Admission, Receipt};

    let root = tempfile::tempdir().unwrap();
    let mut env = publisher_env(root.path());
    env.insert(
        "XDG_CONFIG_HOME".into(),
        root.path().to_string_lossy().into_owned(),
    );
    let config = root.path().join("plangraph");
    fs::create_dir(&config).unwrap();
    fs::write(
        config.join("hosts.json"),
        json!({"version":1,"self":"fixture-writer","hosts":[{
            "id":"fixture-writer", "aliases":["fixture-alias"],"transport":"local","os":"linux",
            "state_dir":root.path(), "session_mb":1,"roles":["implement"], "repos":{},
            "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":1}}
        }]})
        .to_string(),
    )
    .unwrap();
    let words = fixture_words(root.path(), "");
    pick_receipt(root.path());
    let folder = root.path().join("runs/run-fixture");
    let admission = serde_json::from_value::<Receipt<Admission>>(
        json!({
            "schema":1, "attempt":1, "batch_id":"pick-fixture", "writer_run_id":"run-fixture",
            "repository":REPO, "items":[{"key":"sample:BUILD","revision":"r1"}],
            "time":"2026-12-26T10:00:00Z", "state":"admitted", "claimant":"fixture-claimant",
            "epochs":{"sample:BUILD":1}, "computer":"fixture-alias", "branch":"refs/heads/batch/fixture",
            "base_commit":"a".repeat(40),
        }),
    )
    .unwrap();
    write(root.path(), &admission).unwrap();
    let path = folder.join("record.json");
    let mut files = Files::from([("plan.json".into(), plan().to_string().into_bytes())]);
    for (host, computer, stage, started) in [
        ("local", "fixture-writer", "done", AT - 120),
        ("fixture-alias", "fixture-writer", "done", AT - 120),
        (
            "fixture-unmatched",
            "fixture-unmatched",
            "missing",
            AT - 120,
        ),
        (
            "fixture-unmatched",
            "fixture-unmatched",
            "missing",
            AT + 120,
        ),
    ] {
        fs::write(
            &path,
            json!({
                "run_id":"run-fixture", "host":host, "batch_id":"pick-fixture",
                "repository":REPO, "item_keys":["sample:BUILD"], "started": started,
            })
            .to_string(),
        )
        .unwrap();
        publish(&mut files, &env, REPO, AT, &words);
        let output: Value = serde_json::from_slice(&files[FILE]).unwrap();
        assert_eq!(output["batches"].as_array().unwrap().len(), 1, "{host}");
        assert_eq!(output["batches"][0]["computer"], computer);
        assert_eq!(output["batches"][0]["steps"][0]["state"], stage);
        assert_eq!(output["batches"][0]["steps"][1]["state"], stage);
        if host == "fixture-unmatched" {
            let reason = output["reason"].as_str().unwrap();
            assert!(reason.contains("1 run"), "{reason}");
            assert!(reason.contains(host), "{reason}");
        }
    }
}

/// An oversized projection keeps its largest leading prefix and reports the rest.
#[test]
fn an_oversized_release_keeps_attention_order_and_counts_omissions() {
    let root = tempfile::tempdir().unwrap();
    let words = fixture_words(root.path(), "");
    let rows = (0..500)
        .map(|index| {
            let mut row = broken(&[Stage::Review]);
            row.id = format!("pick-{index}");
            row.steps[3].state = match index {
                0 => Status::Broken,
                1 => Status::Waiting,
                _ => Status::Done,
            };
            row.steps[3].reason = Some("x".repeat(1024));
            row
        })
        .collect();
    let bytes = data(rows, &plan(), &Value::Null, &words, AT, None);
    assert!(bytes.len() <= web_history::PUBLIC_LIMIT);
    let output: Value = serde_json::from_slice(&bytes).unwrap();
    let kept = output["batches"].as_array().unwrap();
    assert!(kept.len() >= 2 && kept.len() < 500);
    for (index, row) in kept.iter().enumerate() {
        assert_eq!(row["id"], format!("pick-{index}"));
    }
    assert_eq!(kept[0]["steps"][3]["state"], "broken");
    assert_eq!(kept[1]["steps"][3]["state"], "waiting");
    assert_eq!(output["omitted"], 500 - kept.len());
    let mut next = kept.last().unwrap().clone();
    next["id"] = json!(format!("pick-{}", kept.len()));
    let kept_count = kept.len();
    let mut larger = output;
    larger["batches"].as_array_mut().unwrap().push(next);
    larger["omitted"] = json!(499 - kept_count);
    assert!(larger.to_string().len() > web_history::PUBLIC_LIMIT);
}
