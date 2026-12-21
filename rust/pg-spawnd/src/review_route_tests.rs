use super::*;

/// Priority uses only the legs admitted by the serving route.
#[test]
fn ordinary_review_prefers_helium_then_muse_then_subq_then_sonnet() {
    let args = json!({"role":"review"});
    let helium = json!({"id":LEGACY_ID,"model":LEGACY_MODEL,"harness":"agy"});
    let subq = json!({"id":"opencode-go-subq-savant","harness":"opencode"});
    let muse = json!({"id":"opencode-go-muse-ember","harness":"opencode"});
    let meta = json!({"id":"opencode-meta-muse-ember","harness":"opencode"});
    let sonnet = json!({"id":SONNET_HIGH_MODEL,"harness":"claude"});
    for (legs, first) in [
        (
            vec![sonnet.clone(), muse.clone(), subq.clone(), helium.clone()],
            HELIUM_ID,
        ),
        (
            vec![sonnet.clone(), muse.clone(), subq.clone()],
            "opencode-go-muse-ember",
        ),
        (
            vec![sonnet.clone(), subq.clone()],
            "opencode-go-subq-savant",
        ),
        (vec![sonnet.clone(), muse.clone()], "opencode-go-muse-ember"),
        (vec![sonnet.clone(), meta], "opencode-meta-muse-ember"),
        (vec![sonnet.clone()], SONNET_HIGH_MODEL),
    ] {
        let input =
            json!({"first_leg":sonnet,"legs":legs,"seat_admission":{"legs":{(LEGACY_ID):3}}});
        let text = select(args.as_object().unwrap(), input.to_string())
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let plan: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(plan["first_leg"]["id"], first);
        if first.starts_with("opencode-") {
            assert_eq!(plan["first_leg"]["effort"], "max");
        }
        assert_eq!(plan["seat_admission"]["legs"][HELIUM_ID], 3);
        assert!(!text.contains(LEGACY_ID));
    }
}

fn planned_review() -> Value {
    let sonnet = json!({"id":SONNET_HIGH_MODEL,"harness":"claude","model":SONNET_HIGH_MODEL,"family":"anthropic"});
    let helium = json!({"id":LEGACY_ID,"model":LEGACY_MODEL,"harness":"agy","family":"gemini"});
    let subq = json!({"id":"opencode-go-subq-savant","harness":"opencode","family":"subq"});
    json!({
        "first_leg":sonnet,
        "legs":[sonnet, subq, helium],
        "review_seats":[sonnet, subq],
        "seat_coverage":[
            {"leg":SONNET_HIGH_MODEL,"covers":["openai"]},
            {"leg":subq["id"],"covers":["openai"]}
        ]
    })
}

fn routed(args: Value, input: &Value) -> Value {
    let text = select(args.as_object().unwrap(), input.to_string())
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    serde_json::from_str(&text).unwrap()
}

fn assert_guard(card: Value, seats: bool) {
    let mut plan = planned_review();
    plan["reasons"] = json!(["smart_review_weak_pair"]);
    plan["smart_review_candidates"] = json!([SONNET_HIGH_MODEL]);
    for pin in [
        json!({}),
        json!({"leg":HELIUM_ID}),
        json!({"model":HELIUM_MODEL}),
    ] {
        let mut args = pin;
        args["role"] = json!("review");
        args["seats"] = json!(seats);
        args["no_fallthrough"] = json!(true);
        args["card"] = card.clone();
        let output = routed(args, &plan);
        assert_eq!(output["first_leg"], plan["first_leg"]);
        assert_eq!(output["legs"][0], plan["legs"][0]);
        assert_eq!(output["legs"][1], plan["legs"][1]);
        assert_eq!(output["legs"][2]["id"], HELIUM_ID);
        for key in [
            "review_seats",
            "seat_coverage",
            "reasons",
            "smart_review_candidates",
        ] {
            assert_eq!(output[key], plan[key], "{key}");
        }
    }
}

macro_rules! guarded_case {
    ($name:ident, $card:expr) => {
        #[test]
        fn $name() {
            assert_guard($card, false);
        }
    };
}

guarded_case!(auth_keeps_route_order, json!({"risk_tags":["auth"]}));
guarded_case!(secrets_keep_route_order, json!({"risk_tags":["secrets"]}));
guarded_case!(
    other_risk_tags_keep_route_order,
    json!({"risk_tags":["public-contract"]})
);
guarded_case!(
    sensitive_paths_keep_route_order,
    json!({"diff_ref":{"paths":["src/session_token.rs"]}})
);
guarded_case!(privacy_keeps_route_order, json!({"privacy":"sensitive"}));
guarded_case!(
    privacy_sensitive_keeps_route_order,
    json!({"privacy_sensitive":true})
);
guarded_case!(
    effort_decision_keeps_route_order,
    json!({"effort_decision":"D-6804"})
);
guarded_case!(
    delta_document_keeps_route_order,
    json!({"review_document":"train_delta"})
);
guarded_case!(
    large_context_keeps_route_order,
    json!({"estimate_tokens":1_048_577})
);
guarded_case!(
    required_pair_keeps_route_order,
    json!({"required_review_pair":true})
);
guarded_case!(review_parts_keep_route_order, json!({"review_parts":true}));
guarded_case!(
    required_witness_keeps_route_order,
    json!({"witness_required":true})
);

#[test]
fn seats_request_keeps_route_order() {
    assert_guard(json!({}), true);
}

#[test]
fn projection_does_not_rewrite_writer_snapshot_or_diagnostics() {
    let mut plan = planned_review();
    let legacy = plan["legs"][2].clone();
    plan["work_mode_writer_legs"] = json!([legacy]);
    plan["skipped"] = json!([{"leg":LEGACY_ID,"reason":LEGACY_MODEL}]);
    plan["reasons"] = json!([LEGACY_ID, LEGACY_MODEL]);
    plan["placement"] = json!({(LEGACY_ID):LEGACY_MODEL});
    plan["seat_admission"] = json!({"legs":{(LEGACY_ID):3},"label":LEGACY_ID});
    let output = routed(json!({"role":"review"}), &plan);
    for key in ["work_mode_writer_legs", "skipped", "reasons", "placement"] {
        assert_eq!(output[key], plan[key], "{key}");
    }
    assert_eq!(
        output["seat_admission"],
        json!({"legs":{(HELIUM_ID):3},"label":LEGACY_ID})
    );
    assert_eq!(output["first_leg"]["id"], HELIUM_ID);
    assert_eq!(output["review_seats"][0], output["first_leg"]);
    assert_eq!(
        output["seat_coverage"][0],
        json!({"leg":HELIUM_ID,"covers":["openai"]})
    );
    assert_eq!(
        output["review_seats"][1]["id"],
        plan["review_seats"][1]["id"]
    );
    assert_eq!(output["seat_coverage"][1], plan["seat_coverage"][1]);
}

#[test]
fn helium_candidate_scores_survive_attempt_and_shadow_projection() {
    let mut plan = planned_review();
    plan["candidates"] = json!([
        {"leg":LEGACY_ID,"u_core":0.75,"p_source":"measured","n":13,"note":LEGACY_ID},
        {"leg":SONNET_HIGH_MODEL,"u_core":0.4}
    ]);
    let output = routed(json!({"role":"review"}), &plan);
    assert_eq!(output["candidates"][0]["leg"], HELIUM_ID);
    assert_eq!(output["candidates"][0]["note"], LEGACY_ID);
    assert_eq!(output["candidates"][1], plan["candidates"][1]);
    let shadow = crate::route_utility_shadow::line("review", &output, 1.0);
    assert_eq!(shadow["u_core"][HELIUM_ID], 0.75);
    assert_eq!(shadow["utility"][0], HELIUM_ID);
    let receipt = crate::attempt_outcome::project(json!({
        "run_id":"run-fixture","host":"fixture","role":"review","status":"completed",
        "ended":1,"exit_code":0,"chosen_leg":output["first_leg"],"plan":output
    }))
    .unwrap();
    assert_eq!(
        receipt["route"]["top5"][0],
        json!({"leg":HELIUM_ID,"u_core":0.75,"p_source":"measured","n":13,"effort":null})
    );
}

#[test]
fn cli_selectors_report_witness_precedence_for_both_harnesses() {
    for model in ["omniroute/example/reviewer", "mimo/reviewer"] {
        let mut plan = planned_review();
        let witness = json!({"id":"witness","harness":"opencode","model":model});
        plan["legs"]
            .as_array_mut()
            .unwrap()
            .insert(0, witness.clone());
        plan["first_leg"] = witness;
        for kind in ["agy-cli", "claude-cli"] {
            let args = json!({"role":"review","leg":kind});
            let error = select(args.as_object().unwrap(), plan.to_string()).unwrap_err();
            assert_eq!(
                error.into_error_data().message,
                format!(
                    "{kind} would place an unwitnessed review leg ahead of a witness-capable leg"
                )
            );
        }
    }
}

#[test]
fn cli_selector_reports_protected_first_leg() {
    let args = json!({"role":"review","leg":"agy-cli","card":{"risk_tags":["auth"]}});
    let error = select(args.as_object().unwrap(), planned_review().to_string()).unwrap_err();
    assert_eq!(
        error.into_error_data().message,
        "agy-cli would change the first leg of a protected review route"
    );
}

#[test]
fn a_witness_capable_leg_stays_ahead_of_helium() {
    let mut plan = planned_review();
    let witnessed =
        json!({"id":"witnessed","harness":"opencode","model":"omniroute/example/model"});
    plan["legs"]
        .as_array_mut()
        .unwrap()
        .insert(0, witnessed.clone());
    plan["first_leg"] = witnessed.clone();
    for pin in [
        json!({}),
        json!({"leg":HELIUM_ID}),
        json!({"model":HELIUM_MODEL}),
    ] {
        let mut args = pin;
        args["role"] = json!("review");
        let output = routed(args, &plan);
        assert_eq!(output["first_leg"], witnessed);
        assert_eq!(output["legs"][0], witnessed);
    }
}

/// A route consisting solely of retired seats has no admitted leg.
#[test]
fn all_argon_review_route_is_refused() {
    let args = json!({"role":"review"});
    let leg = json!({"id":"agy-gemini-4-argon-low","harness":"agy"});
    let plan = json!({"first_leg":leg,"legs":[leg]});
    let result = select(args.as_object().unwrap(), plan.to_string());
    assert_eq!(
        result
            .expect_err("all legs are retired")
            .into_error_data()
            .message,
        "no admitted review leg"
    );
}

/// Direct launches can name an Argon leg by id or model.
#[test]
fn request_for_launch_refuses_retired_argon_review_legs() {
    let adapter = crate::launch::LaunchAdapter::from_lookup(&|_| None);
    let state = tempfile::tempdir().unwrap();
    for leg in [
        json!({"id":"agy-gemini-4-argon-low"}),
        json!({"model":"gemini-4-argon-medium"}),
    ] {
        let mut request = json!({"role":"review","leg":leg});
        let result =
            adapter.request_for_launch(state.path(), &mut request, std::time::Duration::ZERO);
        let Err(error) = result else {
            panic!("retired review leg reached launch");
        };
        assert_eq!(
            error.into_error_data().message,
            "Argon is retired from the review route"
        );
    }
}
