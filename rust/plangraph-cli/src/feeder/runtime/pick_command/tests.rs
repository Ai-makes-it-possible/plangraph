use super::*;
use pg_worker_core::run::{
    chain_record::LandingQueue, chain_record_pick::Spec, record::run_dir,
    record_io::atomic_write_private,
};

fn item(epoch: u64, revision: &str) -> Item {
    Item {
        key: "demo:ONE".into(),
        epoch,
        revision: revision.into(),
    }
}

fn card(id: &str) -> Value {
    json!({"batch_id":id,"item_keys":["demo:ONE"],"batch_steps":{"base":"1".repeat(40)}})
}

fn live(epoch: u64, revision: &str) -> Result<checks::Rebuilt, String> {
    Ok(checks::Rebuilt {
        item: item(epoch, revision),
        definition: "item".into(),
    })
}

/// Enable the trial and store one sealed pick; return its id.
fn stored_pick(home: &Path) -> String {
    fs::create_dir_all(home.join(".config/plangraph")).unwrap();
    fs::write(
        home.join(".config/plangraph/feeder-live.toml"),
        "live=false\nstarts_per_hour=1\nwriters=1\nprojects=[]\n",
    )
    .unwrap();
    let state = booking::state(home);
    let now = chrono::Utc::now();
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
    waiting["waiting_pick"]["id"].as_str().unwrap().to_owned()
}

/// A launch whose answer is lost stays unanswered and blocks a second start of the pick.
#[test]
fn a_lost_launch_answer_holds_the_pick_as_unanswered() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let id = stored_pick(home);
    let state = booking::state(home);
    let spawner = state.parent().unwrap();
    let lost = start(
        home,
        &state,
        spawner,
        &id,
        |_| live(10, "original"),
        |booked| Err(format!("pick_launch_outcome_unknown: {}", booked.run)),
        |_, _, _| panic!("nothing ended"),
    )
    .unwrap_err();
    let (booked, phase) = Booking::read_attempt(&state, &id).unwrap().unwrap();
    assert!(lost.contains(&booked.run), "{lost}");
    assert_eq!(phase, Some(booking::Dispatch::Unanswered));
    let held = start(
        home,
        &state,
        spawner,
        &id,
        |_| panic!("compared again"),
        |_| panic!("started twice"),
        |_, _, _| (),
    )
    .unwrap_err();
    assert!(held.contains("dispatch outcome is unknown"), "{held}");
}

/// A refusal before native entry keeps the pick retryable and gives the start budget back.
#[test]
fn a_refused_launch_settles_the_budget_and_allows_a_retry() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let id = stored_pick(home);
    let state = booking::state(home);
    let spawner = state.parent().unwrap();
    let settled = std::cell::RefCell::new(Vec::new());
    let refused = start(
        home,
        &state,
        spawner,
        &id,
        |_| live(10, "original"),
        |booked| {
            Ok(
                json!({"run_id":booked.run,"status":"refused","reason":"no place",
                "writer_status_path":booked.status,"feeder_pick_id":id,"item_keys":["demo:ONE"]}),
            )
        },
        |booked, outcome, reason| {
            settled
                .borrow_mut()
                .push((booked.run.clone(), outcome.to_owned(), reason.to_owned()));
        },
    )
    .unwrap_err();
    assert_eq!(refused, "no place");
    let (booked, phase) = Booking::read_attempt(&state, &id).unwrap().unwrap();
    assert!(booked.refused);
    assert_eq!(phase, Some(booking::Dispatch::Armed));
    assert_eq!(
        *settled.borrow(),
        [(
            booked.run.clone(),
            "capacity".to_owned(),
            "no place".to_owned()
        )]
    );
    let second = start(
        home,
        &state,
        spawner,
        &id,
        |_| live(10, "original"),
        |booked| Err(format!("never sent {}", booked.run)),
        |_, _, _| (),
    )
    .unwrap_err();
    assert!(second.starts_with("never sent"), "{second}");
}

/// Store a sealed trial pick, book before the runner sees it and settle only that receipt.
#[test]
fn named_pick_uses_one_booking_per_native_attempt() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let id = stored_pick(home);
    let id = id.as_str();
    let state = booking::state(home);
    let spawner = state.parent().unwrap();
    let now = chrono::Utc::now();
    let use_runner = |booking: &Booking| {
        let sent = booking.card();
        let stored = Booking::authorize(&state, &sent)?.expect("booking was written before launch");
        let (_, phase) = Booking::read_attempt(&state, id).unwrap().unwrap();
        assert_eq!(phase, Some(booking::Dispatch::Armed));
        assert!(Booking::has_history(&state, id).unwrap());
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
            |_, _, _| (),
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
        |_, _, _| (),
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
            |_, _, _| (),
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
        start(
            home,
            &state,
            spawner,
            id,
            |_| live(12, "later"),
            use_runner,
            |_, _, _| ()
        )
        .unwrap_err(),
        "item_epoch_changed"
    );
    let second = start(
        home,
        &state,
        spawner,
        id,
        |_| live(11, "released"),
        use_runner,
        |_, _, _| (),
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
