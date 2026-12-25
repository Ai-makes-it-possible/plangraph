use super::*;

/// One outside family is enough unless the card asks for a pair (D-7461).
#[test]
fn a_review_without_a_pair_card_starts_its_one_seat() {
    let root = tempfile::tempdir().unwrap();
    let sonnet = json!({"id":"claude-sonnet-5-5-high","family":"claude"});
    let route = json!({"legs":[sonnet],"first_leg":sonnet,"review_seats":[sonnet],"reasons":[]});
    for pair in [false, true] {
        let args = json!({"role":"review","dry_run":true,"writer_families":["gpt"],
                          "card":{"risk":"high","required_review_pair":pair}});
        let outcome = dispatch_using(
            root.path(),
            "fixture",
            args.as_object().unwrap(),
            &route,
            crate::test_python::command(),
            |_, plan| Ok(plan["first_leg"].clone()),
        )
        .map(|outcome| outcome["seats"].clone())
        .map_err(|error| error.into_error_data().message.to_string());
        if pair {
            assert!(outcome.unwrap_err().contains("MISSING second family"));
        } else {
            assert_eq!(outcome, Ok(json!([sonnet])));
        }
    }
}

/// The allocator's first slot can use an owned spare while its peer keeps its own families.
#[test]
fn selected_pair_records_an_exhausted_slot_and_keeps_the_other_seat() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path();
    let leg = |id: &str, family: &str| json!({"id":id,"family":family});
    let a = leg("primary-a", "muse");
    let b = leg("primary-b", "google");
    let route = json!({
        "legs": [a, b, leg("spare-a", "subq"), leg("spare-b", "claude"),
            leg("spare-b-alias", "anthropic"), leg("writer", "gpt")],
        "review_seats": [a,b], "reasons": [],
    });
    let args = json!({
        "role":"review","card":{"title":"Fixture"},"writer_families":["openai"],
    });
    let started = std::cell::RefCell::new(Vec::new());
    let output = dispatch_using(
        state,
        "fixture",
        args.as_object().unwrap(),
        &route,
        crate::test_python::command(),
        |seat, plan| {
            assert_eq!(seat.get("no_fallthrough"), None);
            assert_eq!(seat.get(super::super::FLAG), Some(&json!(true)));
            let id = plan["first_leg"]["id"].as_str().unwrap();
            started.borrow_mut().push(id.to_owned());
            if id == "spare-a" {
                return crate::spawn::save(
                    state,
                    "fixture",
                    json!({
                        "role":"review","chosen_leg":plan["first_leg"],"plan":plan,
                        "exit_code":0,"stdout_tail":"FILES READ: item.rs\nVERDICT: PASS\n",
                    }),
                    Status::Completed,
                );
            }
            Err(refused("seat_queue_timeout: fixture".into()))
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(
        started.into_inner(),
        [
            "primary-a",
            "spare-a",
            "primary-b",
            "spare-b",
            "spare-b-alias",
        ]
    );
    assert_eq!(output["status"], "failed");
    assert_eq!(output["seats"][0]["chosen_leg"]["id"], "spare-a");
    let spare = &output["seats"][0]["plan"]["seat_coverage"][0];
    assert_eq!(spare["leg"], "spare-a");
    assert_eq!(spare["family"], "subq");
    assert_eq!(spare["keeper_family"], "subq");
    assert_eq!(spare["eligible_families"], json!(["meta", "subq"]));
    let refusal = &output["seats"][1];
    assert_eq!(refusal["status"], "refused");
    assert_eq!(refusal["chosen_leg"]["id"], "primary-b");
    assert_eq!(refusal["plan"]["seat_coverage"][0]["leg"], "primary-b");
    assert_eq!(
        refusal["plan"]["seat_coverage"][0]["eligible_families"],
        json!(["anthropic", "google"])
    );
    assert_eq!(refusal["plan"]["skipped"].as_array().unwrap().len(), 3);
    let saved = crate::records::read_record(state, &refusal["run_id"])
        .ok()
        .unwrap();
    assert_eq!(saved["seat_group"], output["seat_group"]);
}

/// Refusals of the writer run filter the list the slot really retries, not only its first leg.
#[test]
fn selected_pair_never_retries_into_a_refused_leg() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path();
    let writer = "run-00000000000000000000000000000001";
    for (id, leg) in [("2", "primary-b"), ("3", "spare-b-alias")] {
        let run = format!("run-0000000000000000000000000000000{id}");
        let extra = json!({"stderr_tail":"HTTP 410: gone"});
        let mut record = crate::runs::create(state, &run, "fixture", extra, Status::Failed)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert!(crate::review_part_executor::stop::refuse_gone(
            state,
            Some(writer),
            &mut record,
            &json!({"id":leg,"model":leg})
        ));
    }
    let leg = |id: &str, family: &str| json!({"id":id,"family":family});
    let a = leg("primary-a", "muse");
    let b = leg("primary-b", "google");
    let route = json!({
        "legs": [a, b, leg("spare-a", "subq"), leg("spare-b", "claude"),
            leg("spare-b-alias", "anthropic"), leg("writer", "gpt")],
        "review_seats": [a,b], "reasons": [],
    });
    let args = json!({"role":"review","card":{"native_writer_run":writer},
        "writer_families":["openai"]});
    let started = std::cell::RefCell::new(Vec::new());
    dispatch_using(
        state,
        "fixture",
        args.as_object().unwrap(),
        &route,
        crate::test_python::command(),
        |_, plan| {
            let id = plan["first_leg"]["id"].as_str().unwrap().to_owned();
            assert!(!plan["legs"].to_string().contains("primary-b"), "{plan}");
            started.borrow_mut().push(id);
            Err(refused("seat_queue_timeout: fixture".into()))
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(started.into_inner(), ["primary-a", "spare-a", "spare-b"]);
}

/// Neither slot can claim a reviewer family inherited from the reviewed run.
#[test]
fn selected_pair_refuses_the_reviewed_runs_family_before_launch() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path();
    let source = new_run_id();
    let row = json!({"role":"implement","given_writer_families":["openai"]});
    pg_worker_core::run::record::RunRecord::create(
        state,
        &source,
        "fixture",
        row.as_object().unwrap().clone(),
        Status::Completed,
        1.0,
    )
    .unwrap();
    let a = json!({"id":"primary-a","family":"gpt"});
    let b = json!({"id":"primary-b","family":"google"});
    let route = json!({"legs":[a,b],"review_seats":[a,b]});
    let args = json!({"role":"review","card":{"title":"Fixture"},"review_of":source});
    let error = dispatch_using(
        state,
        "fixture",
        args.as_object().unwrap(),
        &route,
        crate::test_python::command(),
        |_, _| panic!("a writer's family cannot own a review slot"),
    )
    .unwrap_err()
    .into_error_data();
    assert!(
        error.message.contains("review seat is a writer family"),
        "{error:?}"
    );
}
