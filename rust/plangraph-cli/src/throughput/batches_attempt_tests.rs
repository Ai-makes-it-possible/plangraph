use super::*;

/// A newer pick-only attempt supersedes an admitted run inside or outside the cutoff.
#[test]
fn the_latest_pick_wins_over_an_older_admission() {
    for gap in [3600, WINDOW + 1] {
        let mut old = full();
        for (_, step) in &mut old {
            step.common.time -= chrono::Duration::seconds(gap);
        }
        let mut pick = full().remove(0);
        pick.1.common.writer_run_id = "run-retry".into();
        let retry = Run {
            id: "run-retry".into(),
            ..run(vec![pick])
        };
        let rows = project([run(old), retry], REPO, NOW);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].steps[0].state, Status::Done);
        assert_eq!(rows[0].steps[1].state, Status::Missing);
    }
}

#[test]
fn landing_waits_include_times_and_reasons() {
    let root = tempfile::tempdir().unwrap();
    let chain = root.path().join("runs/run-fixture/chain");
    std::fs::create_dir_all(&chain).unwrap();
    for (state, reason) in [
        ("queued", "The pull request is queued."),
        ("waiting", "Merge time pending"),
    ] {
        let mut row = landing_queue();
        row["state"] = json!(state);
        row["merge_time"] = Value::Null;
        if state == "waiting" {
            row["reason"] = json!(reason);
        }
        std::fs::write(chain.join(LandingQueue::FILE), row.to_string()).unwrap();
        let receipt = chain_record::read::<LandingQueue>(root.path(), "run-fixture")
            .unwrap()
            .unwrap();
        let evidence = (Slot::Queue, Observation::from_receipt(receipt));
        let rows = project([run(vec![evidence])], REPO, NOW);
        let step = &rows[0].steps[4];
        assert_eq!(step.state, Status::Waiting);
        assert!(step.at.is_some());
        assert_eq!(step.reason.as_deref(), Some(reason));
    }
    let mut invalid = landing_queue();
    invalid["merge_time"] = Value::Null;
    std::fs::write(chain.join(LandingQueue::FILE), invalid.to_string()).unwrap();
    assert!(chain_record::read::<LandingQueue>(root.path(), "run-fixture").is_err());
}

#[test]
fn a_future_dated_write_still_replaces_old_downstream_evidence() {
    let mut records = full();
    let mut latest = written();
    latest["attempt"] = json!(2);
    latest["head"] = json!("b".repeat(40));
    latest["time"] = json!("2026-12-27T10:00:00Z");
    records.push(observed::<Write>(&latest));
    let rows = project([run(records)], REPO, NOW);
    assert_eq!(rows[0].steps[2].state, Status::Done);
    assert!(rows[0].steps[3..7]
        .iter()
        .all(|step| step.state == Status::Missing));
}

#[test]
fn a_skewed_writer_clock_does_not_hide_matching_install_and_close_proof() {
    let mut records = full();
    let mut write = written();
    write["time"] = json!("2026-12-26T11:00:00Z");
    records[2] = observed::<Write>(&write);
    let mut activation = install();
    activation["entries"][0]["watch_end"] = json!("2026-12-26T11:01:00Z");
    records[5] = observed::<Install>(&activation);
    let rows = project([run(records)], REPO, NOW);
    assert!(rows[0].steps[4..7]
        .iter()
        .all(|step| step.state == Status::Done));
}

#[test]
fn unresolved_waits_and_breaks_remain_after_the_activity_window() {
    let now = NOW + WINDOW + 1;
    for (state, status) in [("waiting", Status::Waiting), ("broken", Status::Broken)] {
        let mut open = written();
        open["state"] = json!(state);
        open["reason"] = json!("The check needs attention");
        let rows = project([run(vec![observed::<Write>(&open)])], REPO, now);
        assert_eq!(rows[0].steps[2].state, status);

        let mut done = written();
        done["attempt"] = json!(2);
        let rows = project(
            [run(vec![
                observed::<Write>(&open),
                observed::<Write>(&done),
            ])],
            REPO,
            now,
        );
        assert!(rows.is_empty());
    }
}

/// A refusal, a HIGH finding or unrelated coverage cannot support an accepted review.
#[test]
fn contradictory_accepted_seats_cannot_prove_review() {
    for (key, value) in [
        ("verdict", json!("REQUEST_CHANGES")),
        ("high", json!(1)),
        ("through", json!("b".repeat(40))),
    ] {
        let mut row = vote();
        row["seats"][0][key] = value;
        let rows = project([run(vec![observed::<Vote>(&row)])], REPO, NOW);
        assert_eq!(rows[0].steps[3].state, Status::Missing);
    }
}
