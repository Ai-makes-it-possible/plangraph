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

#[test]
fn a_queued_replan_hands_off_to_the_routed_writer_with_its_prompt() {
    use pg_worker_core::run::{supervise::Config, supervisor::SupervisorCfg};
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let runs = Runs::new(Arc::new(
        Supervisor::new(SupervisorCfg::new(Config {
            state_dir: state.to_owned(),
            ..Config::default()
        }))
        .unwrap(),
    ));
    let mut args = crate::round_replan::tests::history(state, &[5, 5, 5]);
    args.get_mut("card").unwrap()["batch_key"] = json!("p:I");
    let prompt = "Fix the failures using the acknowledged replan.";
    args.insert("prompt".into(), json!(prompt));
    let route = json!({"first_leg":{"id":"fixture-writer","family":"test","harness":"fixture"}});
    let blocked = runs
        .spawn_using(
            state,
            &args,
            "fixture",
            json!("implement"),
            route.clone(),
            |_, _| panic!("writer launched before the planner reported"),
        )
        .ok()
        .unwrap();
    assert_eq!(blocked["reason"], "round_replan_pending");
    assert_eq!(
        crate::round_replan_ports::tests::run_fixture_pass(state)[0].1,
        "done"
    );

    args.insert("dry_run".into(), json!(true));
    let handed_off = runs
        .spawn_using(
            state,
            &args,
            "fixture",
            json!("implement"),
            route,
            |_, request| {
                assert_eq!(request["leg"]["id"], "fixture-writer");
                assert_eq!(request["prompt"], prompt);
                Ok(crate::launch::LaunchSpec {
                    argv: vec!["fixture-writer".into()],
                    cwd: state.to_owned(),
                    env: BTreeMap::new(),
                    stdin: Some(prompt.into()),
                    prompt: Some(prompt.into()),
                    warnings: None,
                    events: None,
                    split_inline_diff: false,
                    max_request_tokens: None,
                })
            },
        )
        .ok()
        .unwrap();
    assert_eq!(handed_off["status"], "dry_run");
    assert_eq!(handed_off["writer_round"], 4);
    assert_eq!(handed_off["round_escalation"], 1);
}
