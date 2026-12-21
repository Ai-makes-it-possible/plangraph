use super::*;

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

/// Make a minimal admitted review leg.
fn leg(id: &str, harness: &str, model: &str) -> Value {
    json!({"id":id,"harness":harness,"model":model})
}

/// Ordinary rank and serving identity apply after admission, including risk-based coverage.
#[test]
fn ordinary_review_prefers_helium_then_muse_then_subq_then_sonnet() {
    let hydrogen = leg(
        "agy-gemini-4-hydrogen-high",
        "agy",
        "gemini-4-hydrogen-high",
    );
    let sonnet = leg("claude-sonnet-5-5-high", "claude", "claude-sonnet-5-5-high");
    let subq = leg(
        "opencode-go-subq-savant",
        "opencode",
        "opencode-go/subq-savant",
    );
    let muse = leg(
        "opencode-go-muse-ember",
        "opencode",
        "opencode-go/muse-ember-1.1",
    );
    let plan = json!({
        "first_leg":sonnet, "legs":[sonnet,subq,muse,hydrogen],
        "review_seats":[sonnet,hydrogen],
        "seat_coverage":[{"leg":sonnet["id"],"covers":["openai"]},
                         {"leg":hydrogen["id"],"covers":["openai","anthropic"]}]
    });
    for card in [
        json!({}),
        json!({"risk":"high"}),
        json!({"risk":"critical"}),
        json!({"risk_tags":["migration"]}),
    ] {
        let request = json!({"role":"review","card":card,"writer_families":["openai","anthropic"]});
        let output = select(request.as_object().unwrap(), plan.to_string())
            .unwrap_or_else(|err| panic!("{}", err.into_error_data().message));
        let routed: Value = serde_json::from_str(&output).unwrap();
        let ids: Vec<_> = routed["legs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|leg| leg["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            [
                "agy-gemini-helium-high",
                "opencode-go-muse-ember",
                "opencode-go-subq-savant",
                "claude-sonnet-5-5-high"
            ]
        );
        assert_eq!(routed["legs"][1]["effort"], "max");
        assert_eq!(
            routed["seat_coverage"][0]["covers"],
            json!(["openai", "anthropic"])
        );
        assert_eq!(routed["seat_coverage"][1]["covers"], json!(["openai"]));
    }
}

/// CLI transport selectors cannot bypass the admitted witness or protected first leg.
#[test]
fn cli_selectors_preserve_witness_and_protected_precedence() {
    let witness = leg("mimo-v2.6-pro", "opencode", "mimo/mimo-v2.6-pro");
    for (selector, target) in [
        (
            "agy-cli",
            leg(
                "agy-gemini-4-hydrogen-high",
                "agy",
                "gemini-4-hydrogen-high",
            ),
        ),
        (
            "claude-cli",
            leg("claude-sonnet-5-5-high", "claude", "claude-sonnet-5-5-high"),
        ),
    ] {
        let card = json!({"role":"review","leg":selector});
        let request = card.as_object().unwrap();
        let plan = json!({"first_leg":witness,"legs":[witness,target]});
        let message = |args, plan: Value| match select(args, plan.to_string()) {
            Ok(_) => String::from("selected"),
            Err(error) => error.into_error_data().message.into_owned(),
        };
        assert_eq!(
            message(request, plan),
            format!(
                "{selector} would place an unwitnessed review leg ahead of a witness-capable leg"
            )
        );
        let protected = json!({"role":"review","leg":selector,"card":{"risk_tags":["auth"]}});
        let subq = leg(
            "opencode-go-subq-savant",
            "opencode",
            "opencode-go/subq-savant",
        );
        let plan = json!({"first_leg":subq,"legs":[subq,target]});
        assert_eq!(
            message(protected.as_object().unwrap(), plan),
            format!("{selector} would change the first leg of a protected review route")
        );
        assert_eq!(
            message(request, json!({"first_leg":witness,"legs":[witness]})),
            NO_LEG
        );
    }
}

/// Every protected input keeps the admitted order, including a Helium pin.
#[test]
fn guarded_review_and_health_keep_planner_order() {
    let sonnet = leg("claude-sonnet-5-5-high", "claude", "claude-sonnet-5-5-high");
    let hydrogen = leg(
        "agy-gemini-4-hydrogen-high",
        "agy",
        "gemini-4-hydrogen-high",
    );
    let plan = json!({"first_leg":sonnet, "legs":[sonnet,hydrogen]});
    for (card, writers) in [
        (json!({"risk_tags":["auth"]}), json!([])),
        (json!({"risk_tags":["secrets"]}), json!([])),
        (json!({"witness_required":true}), json!([])),
        (
            json!({"review_document":"train_delta","witness_required":true}),
            json!([]),
        ),
        (json!({"effort_decision":"D-6804"}), json!([])),
        (json!({}), json!(["openai"])),
        (json!({}), json!(["openai", "google"])),
        (json!({"review_parts":true}), json!([])),
        (json!({"required_review_pair":true}), json!([])),
        (json!({"estimate_tokens":1048577}), json!([])),
    ] {
        let args = json!({"role":"review","card":card,"writer_families":writers});
        let routed = select(args.as_object().unwrap(), plan.to_string())
            .unwrap_or_else(|err| panic!("{}", err.into_error_data().message));
        let routed: Value = serde_json::from_str(&routed).unwrap();
        assert_eq!(routed["legs"], plan["legs"], "{args}");
        let pinned = json!({"role":"review","card":card,"writer_families":writers,
                            "leg":"agy-gemini-helium-high"});
        let err =
            select(pinned.as_object().unwrap(), plan.to_string()).expect_err("protected first");
        assert!(err
            .into_error_data()
            .message
            .contains("would change the first leg"));
    }

    let witness = leg("mimo-v2.6-pro", "opencode", "mimo/mimo-v2.6-pro");
    let mut plan = json!({"first_leg":witness, "legs":[witness,hydrogen]});
    let records: Vec<_> = (0..10)
        .map(|i| {
            json!({"role":"review","status":"completed",
        "ended":i + 1,"run_id":format!("fixture-{i}"),"chosen_leg":witness})
        })
        .collect();
    crate::review_health::demote(std::path::Path::new(""), &mut plan, &records);
    assert_eq!(plan["first_leg"], witness);
    assert_eq!(plan["review_health_alerts"][0]["leg"], witness["id"]);
}

/// Both telemetry paths join the selected Helium identity to its admitted score.
#[test]
fn helium_candidate_scores_survive_attempt_and_shadow_projection() {
    let hydrogen = leg(
        "agy-gemini-4-hydrogen-high",
        "agy",
        "gemini-4-hydrogen-high",
    );
    let plan = json!({"first_leg":hydrogen,"legs":[hydrogen],
        "writer_snapshot":{"eligible":[hydrogen]},
        "candidates":[{"leg":hydrogen["id"],"u_core":0.75}]});
    let request = json!({"role":"review"});
    let output = select(request.as_object().unwrap(), plan.to_string())
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let routed: Value = serde_json::from_str(&output).unwrap();
    let shadow = crate::route_utility_shadow::line("review", &routed, 1.0);
    assert_eq!(shadow["u_core"]["agy-gemini-helium-high"], 0.75);
    let attempt = crate::attempt_outcome::project(json!({
        "run_id":"fixture","host":"fixture","role":"review","status":"completed",
        "exit_code":0,"ended":1.0,"chosen_leg":routed["first_leg"],"plan":routed
    }))
    .unwrap();
    assert_eq!(attempt["route"]["top5"][0]["leg"], "agy-gemini-helium-high");
    assert_eq!(attempt["route"]["top5"][0]["u_core"], 0.75);
    assert_eq!(routed["writer_snapshot"], plan["writer_snapshot"]);
}

/// A protected selector refuses malformed route objects before setting policy fields.
#[test]
fn protected_selector_refuses_non_object_plan() {
    let args = json!({"role":"review","card":{"witness_required":true}});
    for text in ["[]", "true", "null", "42", r#""plan""#] {
        let error = select(args.as_object().unwrap(), text.into()).unwrap_err();
        assert_eq!(error.into_error_data().message, "invalid review route");
    }
}

/// The ordinary transport order cannot revive the operator-held Neon seat.
#[test]
fn held_neon_cannot_precede_sonnet_in_ordinary_review() {
    let neon =
        json!({"id":"agy-gemini-4-neon-medium","model":"gemini-4-neon-medium","harness":"agy"});
    let sonnet =
        json!({"id":"claude-sonnet-5-5-high","model":"claude-sonnet-5-5-high","harness":"claude"});
    let plan = json!({"first_leg":sonnet,"legs":[sonnet,neon],"review_seats":[neon,sonnet],
        "seat_coverage":[{"leg":neon["id"]},{"leg":sonnet["id"]}]});
    let args = json!({"role":"review"});
    let routed = select(args.as_object().unwrap(), plan.to_string())
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let output: Value = serde_json::from_str(&routed).unwrap();
    assert_eq!(output["first_leg"], sonnet);
    assert_eq!(output["legs"], json!([sonnet]));
    assert_eq!(output["review_seats"], json!([sonnet]));
    assert_eq!(output["seat_coverage"], json!([{"leg":sonnet["id"]}]));
}

/// Smart retry retains native Muse and skips unselected gateway legs.
#[test]
fn smart_route_includes_native_muse_without_promoting_gateway_legs() {
    let hydrogen =
        json!({"id":"agy-gemini-4-hydrogen-high","harness":"agy","model":"gemini-4-hydrogen-high"});
    let mimo = json!({"id":"mimo-v2.6-flash","model":"mimo/mimo-v2.6-flash"});
    let muse = crate::muse::leg();
    let go = json!({"id":"opencode-go-muse-ember","harness":"opencode"});
    let plan = json!({"first_leg":hydrogen,"legs":[hydrogen,muse,go,mimo],
        "smart_review_candidates":[hydrogen["id"]]});
    let args = json!({"role":"review"});
    let routed = select(args.as_object().unwrap(), plan.to_string())
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let output: Value = serde_json::from_str(&routed).unwrap();
    assert_eq!(
        output["smart_review_candidates"],
        json!([HELIUM_LEG, muse["id"], go["id"]])
    );
}

/// A weak pair promoted to one smart seat carries one matching coverage slot.
#[test]
fn weak_pair_promoted_to_single_helium_slot() {
    let hydrogen =
        json!({"id":"agy-gemini-4-hydrogen-high","harness":"agy","model":"gemini-4-hydrogen-high"});
    let subq = json!({"id":"opencode-go-subq-savant","family":"subq"});
    let flash = json!({"id":"opencode-go-deepseek-v4-flash","family":"deepseek"});
    let plan = json!({"first_leg":subq,"legs":[subq,flash,hydrogen],"review_seats":[subq,flash],
        "reasons":["smart_review_weak_pair"],
        "seat_coverage":[{"leg":subq["id"],"covers":["anthropic"]},{"leg":flash["id"],"covers":["anthropic"]}]});
    let args = json!({"role":"review"});
    let routed = select(args.as_object().unwrap(), plan.to_string())
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let output: Value = serde_json::from_str(&routed).unwrap();
    assert_eq!(output["reasons"], json!(["smart_review_seat"]));
    assert_eq!(output["review_seats"], json!([output["first_leg"]]));
    assert_eq!(
        output["seat_coverage"],
        json!([{"leg":HELIUM_LEG,"covers":["anthropic"]}])
    );

    let muse = crate::muse::leg();
    let pair = json!({"first_leg":muse,"legs":[muse,subq,hydrogen],
        "review_seats":[muse,subq],"reasons":["smart_review_weak_pair"],
        "seat_coverage":[{"leg":muse["id"],"covers":["anthropic"]},
                         {"leg":subq["id"],"covers":["anthropic"]}]});
    let routed = select(args.as_object().unwrap(), pair.to_string())
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let output: Value = serde_json::from_str(&routed).unwrap();
    assert_eq!(output["reasons"], json!(["smart_review_muse_seat"]));
    assert_eq!(output["review_seats"], json!([output["first_leg"], muse]));
    assert_eq!(
        output["seat_coverage"],
        json!([{"leg":HELIUM_LEG,"covers":["anthropic"]},
                                               {"leg":muse["id"],"covers":["anthropic"]}])
    );
}

/// A null leg does not mask an explicit retired model.
#[test]
fn null_leg_does_not_mask_retired_model() {
    let args = json!({"role":"review","leg":null,"model":"gemini-4-argon-low"});
    let err = select(args.as_object().unwrap(), "{}".into()).unwrap_err();
    assert_eq!(
        err.into_error_data().message,
        "Argon is retired from the review route"
    );
}
