use super::*;
use pg_worker_core::run::chain_record_pick::Spec;

/// Store a sealed trial pick, book before the runner sees it and settle only that receipt.
#[test]
fn named_pick_uses_one_booking_per_native_attempt() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    fs::create_dir_all(home.join(".config/plangraph")).unwrap();
    fs::write(
        home.join(".config/plangraph/feeder-live.toml"),
        "live=false\nstarts_per_hour=1\nwriters=1\nprojects=[]\n",
    )
    .unwrap();
    let state = booking::state(home);
    let spawner = state.parent().unwrap();
    let item = |epoch, revision: &str| Item {
        key: "demo:ONE".into(),
        epoch,
        revision: revision.into(),
    };
    let now = chrono::Utc::now();
    let card = |id: &str| json!({"batch_id":id,"item_keys":["demo:ONE"],"batch_steps":{"base":"1".repeat(40)}});
    let mut waiting = json!({});
    store::publish(
        &state,
        now,
        || now.timestamp(),
        Ok(|id: String, made, valid_until| Pick {
            id: id.clone(),
            made,
            valid_until,
            items: vec![item(10, "original")],
            spec: Spec {
                path: "docs/specs/ONE.md".into(),
                commit: "1".repeat(40),
                digest: "spec".into(),
            },
            wish: "demo:WISH-ONE".into(),
            card: card(&id),
            brief: "sealed brief".into(),
        }),
        || Ok(false),
    )
    .unwrap()
    .show(&mut waiting);
    let id = waiting["waiting_pick"]["id"].as_str().unwrap();
    let live = |epoch, revision| {
        Ok(checks::Rebuilt {
            item: item(epoch, revision),
            definition: "item".into(),
        })
    };
    let use_runner = |booking: &Booking| {
        let sent = booking.card();
        let stored = Booking::authorize(&state, &sent)?.expect("booking was written before launch");
        assert_eq!(stored.pick().card, card(id));
        assert_eq!(stored.pick().brief, "sealed brief");
        let row = json!({"run_id":booking.run,"status":"running","base_admitted":true, "role":"implement", "run_kind":"native-codex",
            "writer_status_path":booking.status,"feeder_pick_id":id,"item_keys":["demo:ONE"]});
        let path = run_dir(spawner, &booking.run).unwrap().join("record.json");
        atomic_write_private(&path, row.to_string().as_bytes()).unwrap();
        let busy = start(
            home,
            &state,
            spawner,
            id,
            |_| panic!("compared again"),
            |_| panic!("started twice"),
        )
        .unwrap_err();
        assert!(busy.contains(&booking.run), "{busy}");
        Ok(row)
    };
    let first = start(
        home,
        &state,
        spawner,
        id,
        |_| live(10, "original"),
        use_runner,
    )
    .unwrap();
    let run = first["run_id"].as_str().unwrap();
    let rows = start_record::records(&state).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["event"], "start");
    assert_eq!(rows[1]["event"], "result");
    assert!(rows
        .iter()
        .all(|row| row["run_id"] == run && row["status_path"] == first["writer_status_path"]));
    let refusal = || {
        start(
            home,
            &state,
            spawner,
            id,
            |_| panic!("compared again"),
            |_| panic!("started twice"),
        )
        .unwrap_err()
    };
    assert!(refusal().contains(run));

    let mut failed = first;
    let run = failed["run_id"].as_str().unwrap().to_owned();
    failed["status"] = json!("failed");
    failed["ended"] = json!(now.timestamp());
    failed["exit_code"] = json!(6);
    let path = run_dir(spawner, &run).unwrap().join("record.json");
    atomic_write_private(&path, failed.to_string().as_bytes()).unwrap();
    let released: Receipt<Admission> = serde_json::from_value(json!({
        "schema":1, "batch_id":id, "writer_run_id":run, "repository":"demo/project",
        "items":[{"key":"demo:ONE","revision":"claimed"}], "time":now,
        "attempt":1, "state":"released", "reason":"writer failed", "claimant":"fixture", "epochs":{"demo:ONE":11},
        "launch_claimed":["demo:ONE"], "computer":"fixture", "branch":"refs/heads/lane/fixture",
        "base_commit":"1".repeat(40)
    }))
    .unwrap();
    chain_record::write(spawner, &released).unwrap();
    assert_eq!(
        start(home, &state, spawner, id, |_| live(12, "later"), use_runner).unwrap_err(),
        "item_epoch_changed"
    );
    let second = start(
        home,
        &state,
        spawner,
        id,
        |_| live(11, "released"),
        use_runner,
    )
    .unwrap();
    assert_ne!(second["run_id"], run);
    assert_ne!(second["writer_status_path"], failed["writer_status_path"]);

    let second_run = second["run_id"].as_str().unwrap();
    let merged: Receipt<LandingQueue> = serde_json::from_value(json!({
        "schema":1, "batch_id":id, "writer_run_id":second_run, "repository":"demo/project",
        "items":[{"key":"demo:ONE","revision":"claimed"}], "time":now, "attempt":1,
        "state":"merged", "number":1,"reviewed_head":"1".repeat(40),"merge_commit":"2".repeat(40),
        "merge_run_id":"run-merge","merge_time":now,"since":now
    }))
    .unwrap();
    chain_record::write(spawner, &merged).unwrap();
    failed["run_id"] = second["run_id"].clone();
    failed["writer_status_path"] = second["writer_status_path"].clone();
    let path = run_dir(spawner, second_run).unwrap().join("record.json");
    atomic_write_private(&path, failed.to_string().as_bytes()).unwrap();
    let mut released = released;
    released.common.writer_run_id = second_run.into();
    released.detail.epochs.insert("demo:ONE".into(), 12);
    chain_record::write(spawner, &released).unwrap();
    assert!(refusal().contains(second_run));
}
