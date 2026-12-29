use super::*;
use pg_worker_core::run::chain_record::Landing;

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

/// Missing merge time and a queue without a reason still yield readable waiting stages.
#[test]
fn landing_waits_include_times_and_reasons() {
    for (state, reason) in [
        ("queued", "The pull request is queued."),
        ("merged", "Merge time pending"),
    ] {
        let mut row = landing_queue();
        row["state"] = json!(state);
        row["merge_time"] = Value::Null;
        let evidence = if state == "queued" {
            observed::<LandingQueue>(&row)
        } else {
            row["reason"] = json!(reason);
            observed::<Landing>(&row)
        };
        let rows = project([run(vec![evidence])], REPO, NOW);
        let step = &rows[0].steps[4];
        assert_eq!(step.state, Status::Waiting);
        assert!(step.at.is_some());
        assert_eq!(step.reason.as_deref(), Some(reason));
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
