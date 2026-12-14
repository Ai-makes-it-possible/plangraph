use super::*;

#[test]
fn round_refusal_is_saved_before_launch_and_does_not_consume_a_round() {
    use pg_worker_core::run::{supervise::Config, supervisor::SupervisorCfg};
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = SupervisorCfg::new(Config {
        state_dir: dir.path().to_owned(),
        ..Config::default()
    });
    cfg.max_runs = 1;
    let runs = Runs::new(Arc::new(Supervisor::new(cfg).unwrap()));
    for index in 1..=5 {
        let source = dir.path().join(format!("verdict-{index}.json"));
        std::fs::write(
            &source,
            json!({"writer_run_id":format!("run-r{index}"),
            "item_key":"p:I", "pr":null, "verdict":"REQUEST_CHANGES",
            "findings":[]})
            .to_string(),
        )
        .unwrap();
        create(
            dir.path(),
            &format!("run-r{index}"),
            "fixture",
            json!({"role":"implement", "item_key":"p:I", "writer_round":index, "round_verdict_file":source}),
            Status::Completed,
        )
        .ok()
        .unwrap();
    }
    let args = json!({"card":{"item_key":"p:I"},"prompt":"p"});
    for _ in 0..2 {
        let result = runs
            .spawn_using(
                dir.path(),
                args.as_object().unwrap(),
                "fixture",
                json!("implement"),
                json!({}),
                |_, _| panic!("refused writer launched"),
            )
            .ok()
            .unwrap();
        assert_eq!(result["status"], "refused");
        assert_eq!(result["reason"], "no_progress");
        assert_eq!(result["item_key"], "p:I");
        assert!(result["writer_round"].is_null());
        let saved = crate::records::read_record(dir.path(), &result["run_id"])
            .ok()
            .unwrap();
        assert_eq!(saved["reason"], "no_progress");
    }
}

/// A real stall waits for the planner and report before the next routed writer can start.
#[test]
fn stalled_writer_launches_after_the_planning_leg_delivers_the_replan() {
    use crate::round_replan_ports::{pass, tests::fixture::Recorder};
    use pg_worker_core::run::{supervise::Config, supervisor::SupervisorCfg};

    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let runs = Runs::new(Arc::new(
        Supervisor::new(SupervisorCfg::new(Config {
            state_dir: state.into(),
            ..Config::default()
        }))
        .unwrap(),
    ));
    let args = json!({"prompt":"Continue with the planned slice",
        "card":{"item_key":"p:I","batch_key":"p:LEDGER","pr":"https://forge/p/1",
                "round_cause":"fast_check","failing_checks":5}});
    let args = args.as_object().unwrap();
    for round in 1..=3 {
        let admitted = crate::round_progress::admit(state, args).ok().unwrap();
        let mut fields = admitted.fields.clone();
        fields["role"] = json!("implement");
        create(
            state,
            &format!("run-fix{round}"),
            "fixture",
            fields,
            Status::Completed,
        )
        .ok()
        .unwrap();
    }
    let plan = json!({"first_leg":{"id":"routed-writer","harness":"fixture"}});
    let held = runs
        .spawn_using(
            state,
            args,
            "fixture",
            json!("implement"),
            plan.clone(),
            |_, _| panic!("the writer launched before replan delivery"),
        )
        .ok()
        .unwrap();
    assert_eq!(held["reason"], "round_replan_pending");

    let exec = Recorder {
        expect_check_failures: true,
        ..Recorder::default()
    };
    assert_eq!(pass(state, &exec)[0].1, "done");
    assert_eq!(exec.count("Spawner spawn --role orchestrate"), 1);
    assert!(exec
        .calls
        .borrow()
        .iter()
        .any(|call| call.contains("--leg strongest")));
    let error = runs
        .spawn_using(
            state,
            args,
            "fixture",
            json!("implement"),
            plan,
            |_, request| {
                assert_eq!(request["leg"]["id"], "routed-writer");
                assert_eq!(request["prompt"], "Continue with the planned slice");
                Err(crate::placement::parameter(
                    "fixture captured writer launch",
                ))
            },
        )
        .err()
        .unwrap();
    assert_eq!(
        error.into_error_data().message,
        "fixture captured writer launch"
    );
}
