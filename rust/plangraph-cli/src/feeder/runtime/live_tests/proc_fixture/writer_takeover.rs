//! The runtime's quota and route reads drive the actual launch card and decision row.
use super::*;

const POLICY: &str = r#"
[max_writers]
fixture-worker = 5

[[writer_models]]
model = "gpt-6.2-sol"
quota_provider = "codex"
remaining_floor_percent = 10.0

[[writer_models]]
model = "fixture-second"
quota_provider = "second-pool"
remaining_floor_percent = 30.0
"#;
const THIRD: &str = r#"
[[writer_models]]
model = "fixture-third"
quota_provider = "third-pool"
remaining_floor_percent = 5.0
"#;

/// Install independent writer and review routes for three fixture models.
fn fleet(policy: &str) -> Live {
    let mut live = Live::new("fixture-worker", policy);
    live.options.writer_route = |env, _, _, _, excluded| {
        let legs = match excluded {
            None => json!([
                {"model":"fixture-third","id":"third-leg","family":"third-family","harness":"fixture"},
                {"model":"fixture-second","id":"second-leg","family":"second-family","harness":"fixture"}
            ]),
            Some("second-family") if env.contains_key("FIXTURE_NO_INDEPENDENT_REVIEW") => {
                json!([{"family":"second-family"}])
            }
            Some(_) => json!([{"family":"independent"}]),
        };
        Some(json!({"legs":legs}))
    };
    live
}

/// Exercise both route previews through the checkout's spawner with a policy-sized card.
#[test]
fn writer_order_routes_policy_estimate_through_the_spawner() {
    use pg_worker_core::executable_test_support::write_script;

    let policy = format!("estimate_tokens = 123457\n{POLICY}")
        .replace("fixture-second", "opencode-go/deepseek-v4.1-flash");
    let mut live = Live::new("fixture-worker", &policy);
    let root = live.dir.path();
    let bin = root.join("bin");
    for harness in ["codex", "opencode"] {
        write_script(&bin, harness, "#!/bin/sh\nexit 0\n");
    }
    let cards = root.join("route-cards.jsonl");
    let errors = root.join("route-errors");
    let capture = write_script(
        &bin,
        "capture-route",
        r#"#!/bin/sh
[ "$1:$2:$3:$4" = "-m:plangraph.spawner.cli:route:--card" ] || exit 1
printf '%s\n' "$5" >> "$FIXTURE_ROUTE_CARDS"
exec "$FIXTURE_PYTHON" "$@" 2> "$FIXTURE_ROUTE_ERRORS"
"#,
    );
    let python = crate::test_python::command();
    live.env.extend([
        ("HOME".into(), root.display().to_string()),
        (
            "PLANGRAPH_SPAWN_STATE".into(),
            root.join("spawn").display().to_string(),
        ),
        ("PLANGRAPH_OMNIROUTE_LEG_STATE".into(), "0".into()),
        ("QUOTA_SNAPSHOT_DB".into(), String::new()),
        (
            "PYTHONPATH".into(),
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../src").into(),
        ),
        ("PLANGRAPH_PYTHON".into(), capture.display().to_string()),
        (
            "FIXTURE_PYTHON".into(),
            python.get_program().to_str().unwrap().into(),
        ),
        ("FIXTURE_ROUTE_CARDS".into(), cards.display().to_string()),
        ("FIXTURE_ROUTE_ERRORS".into(), errors.display().to_string()),
    ]);
    live.options.local_quota = |_, _| {
        Ok(json!([
            {"provider":"codex","window_key":"weekly","remaining_percentage":10,"created_at":TICK},
            {"provider":"second-pool","window_key":"weekly","remaining_percentage":90,"created_at":TICK}
        ]))
    };
    let row = live.decide();
    assert_eq!(
        row["decision"],
        "would_spawn",
        "{row}\n{}",
        fs::read_to_string(errors).unwrap()
    );
    assert_eq!(
        row["writer_selection"]["chosen_model"],
        "opencode-go/deepseek-v4.1-flash"
    );
    let received: Vec<Value> = fs::read_to_string(cards)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(received.len(), 2);
    let policy = runtime::load_policy(&live.options.policy).unwrap();
    for card in received {
        assert_eq!(card["estimate_tokens"], policy.estimate_tokens);
    }
}

/// A launch submits the exact selected leg, disables fallthrough and asks for an isolated tree.
#[test]
fn writer_order_pins_the_leg_in_the_spawner_argv() {
    struct Grant;
    struct ClaimLogin;

    impl Transport for ClaimLogin {
        fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
            assert_eq!(verb, "whoami?fmt=json");
            assert!(body.is_none());
            Ok(json!({"name":"fixture-claim-holder"}))
        }
    }

    impl Transport for Grant {
        /// Allow the fixture's reservation and subsequent dispatch.
        fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
            assert_eq!(verb, "feeder_backoff?fmt=json");
            match body.as_ref().and_then(|request| request["op"].as_str()) {
                Some("reserve") => Ok(json!({"granted":true})),
                Some("dispatch") => Ok(json!({"dispatch":true})),
                other => panic!("unexpected Keeper operation {other:?}"),
            }
        }

        fn claimant(&self) -> Option<&dyn Transport> {
            Some(&ClaimLogin)
        }
    }

    let mut live = fleet(POLICY);
    live.options.local_quota = |_, _| {
        Ok(json!([
            {"provider":"codex","window_key":"weekly","remaining_percentage":10,"created_at":TICK},
            {"provider":"second-pool","window_key":"weekly","remaining_percentage":90,"created_at":TICK}
        ]))
    };
    let row = live.decide();
    let start = &row["would_start"][0];
    let card = &start["card"];
    let brief = start["brief"].as_str().unwrap();
    let root = live.dir.path();
    let argv = root.join("spawn-argv");
    let sent = root.join("spawn-card");
    let spawner = pg_worker_core::executable_test_support::write_script(
        &root.join("bin"),
        "capture-spawn",
        r#"#!/bin/sh
[ "$1:$2:$3" = "-m:plangraph.spawner.cli:spawn" ] || exit 1
printf '%s\n' "$@" > "$FIXTURE_SPAWN_ARGV"
for arg do
    case "$arg" in @*) /bin/cat "${arg#@}" > "$FIXTURE_SPAWN_CARD";; esac
done
printf '{"status":"running","run_id":"fixture-routed"}'
"#,
    );
    let mut env = live.env;
    env.extend([
        ("PLANGRAPH_PYTHON".into(), spawner.display().to_string()),
        ("FIXTURE_SPAWN_ARGV".into(), argv.display().to_string()),
        ("FIXTURE_SPAWN_CARD".into(), sent.display().to_string()),
    ]);
    let mut adapter = Adapters {
        keeper: Grant,
        env: &env,
        repo: root.into(),
        state: root.into(),
        host: "fixture-worker".into(),
        gate: None,
    };
    let claims = BTreeMap::from([(card["item_key"].as_str().unwrap().into(), 7)]);
    assert!(adapter.reserve(&claims).unwrap().is_empty());
    let run = adapter.start(card, brief, &claims).unwrap();
    assert_eq!(run["run_id"], "fixture-routed");
    let sent: Value = serde_json::from_slice(&fs::read(sent).unwrap()).unwrap();
    assert_eq!(sent["claimant"], "fixture-claim-holder");
    assert_eq!(sent["claim_epochs"], json!(claims));
    let argv = fs::read_to_string(argv).unwrap();
    let args: Vec<_> = argv.lines().collect();
    assert!(
        args.windows(2).any(|args| args == ["--leg", "second-leg"]),
        "{args:?}"
    );
    assert!(args.contains(&"--leg-only"), "{args:?}");
    assert!(args.contains(&"--run-worktree"), "{args:?}");
    assert!(
        args.windows(2).any(|args| {
            args == [
                "--override-reason",
                "feeder writer order selected this admitted leg",
            ]
        }),
        "{args:?}"
    );
}

/// The second writer takes over at equality and the first regains priority on a fresh reset.
#[test]
fn writer_order_takes_over_and_returns_on_reset() {
    let mut live = fleet(POLICY);
    live.options.local_quota = |_, _| {
        Ok(json!([
            {"provider":"codex","window_key":"weekly","remaining_percentage":10,"created_at":TICK},
            {"provider":"second-pool","window_key":"weekly","remaining_percentage":31,"created_at":TICK},
        ]))
    };
    let row = live.decide();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(
        row["writer_selection"],
        json!({
            "chosen_model":"fixture-second","leg":"second-leg",
            "skipped":[{"model":"gpt-6.2-sol","reason":"ceiling"}]
        })
    );
    let launch = &row["would_start"][0];
    assert_eq!(launch["writer_selection"], row["writer_selection"]);
    assert_eq!(launch["card"]["feeder_writer_leg"], "second-leg");
    assert!(launch["card"]["run_kind"].is_null());
    assert!(launch["brief"]
        .as_str()
        .unwrap()
        .contains("exclude the second-family writer family"));

    live.options.local_quota = |_, _| {
        Ok(json!([
            {"provider":"codex","window_key":"weekly","remaining_percentage":10,"created_at":TICK-1},
            {"provider":"codex","window_key":"weekly","remaining_percentage":90,"created_at":TICK},
            {"provider":"second-pool","window_key":"weekly","remaining_percentage":31,"created_at":TICK}
        ]))
    };
    let row = live.decide();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["writer_selection"]["chosen_model"], "gpt-6.2-sol");
    assert_eq!(row["writer_selection"]["skipped"], json!([]));
    assert_eq!(row["card"]["run_kind"], "native-codex");
}

/// An unread or old observation cannot rescue a fleet whose fresh budgets are exhausted.
#[test]
fn writer_order_refuses_exhausted_stale_and_unknown_budgets() {
    let mut live = fleet(&format!("{POLICY}{THIRD}"));
    live.options.local_quota = |_, _| {
        Ok(json!([
            {"provider":"codex","window_key":"weekly","remaining_percentage":10,"created_at":TICK},
            {"provider":"second-pool","window_key":"weekly","remaining_percentage":98,"created_at":TICK-11_000},
            {"provider":"second-pool","window_key":"daily","remaining_percentage":98,"created_at":TICK}
        ]))
    };
    let row = live.decide();
    assert_eq!(row["decision"], "refused", "{row}");
    assert!(row["writer_selection"]["chosen_model"].is_null());
    assert_eq!(
        row["writer_selection"]["skipped"],
        json!([
            {"model":"gpt-6.2-sol","reason":"ceiling"},
            {"model":"fixture-second","reason":"stale"},
            {"model":"fixture-third","reason":"unknown"}
        ])
    );
    assert!(row["would_start"].is_null());

    live.options.local_quota = |_, _| {
        Ok(json!([
            {"provider":"codex","window_key":"weekly","remaining_percentage":10,"created_at":TICK},
            {"provider":"second-pool","window_key":"weekly","remaining_percentage":30,"created_at":TICK},
            {"provider":"third-pool","window_key":"weekly","remaining_percentage":5,"created_at":TICK}
        ]))
    };
    let row = live.decide();
    assert_eq!(row["decision"], "refused", "{row}");
    assert!(row["would_start"].is_null());
    assert!(row["writer_selection"]["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["reason"] == "ceiling"));
}

/// An available budget still needs a route and a reviewer outside the writer family.
#[test]
fn writer_order_skips_unroutable_or_unreviewable_models() {
    let policy = format!("{POLICY}{THIRD}").replace("fixture-third", "unroutable-model");
    let mut live = fleet(&policy);
    live.env
        .insert("FIXTURE_NO_INDEPENDENT_REVIEW".into(), "1".into());
    live.options.local_quota = |_, _| {
        Ok(json!([
            {"provider":"codex","window_key":"weekly","remaining_percentage":10,"created_at":TICK},
            {"provider":"second-pool","window_key":"weekly","remaining_percentage":80,"created_at":TICK},
            {"provider":"third-pool","window_key":"weekly","remaining_percentage":80,"created_at":TICK}
        ]))
    };
    let row = live.decide();
    assert_eq!(row["decision"], "refused", "{row}");
    assert_eq!(
        row["writer_selection"]["skipped"],
        json!([
            {"model":"gpt-6.2-sol","reason":"ceiling"},
            {"model":"fixture-second","reason":"no_independent_reviewer"},
            {"model":"unroutable-model","reason":"no_route"}
        ])
    );
}

/// A live tick hands the selected fallback leg to the launch effect after claiming the item.
#[test]
fn writer_order_starts_the_selected_leg() {
    #[derive(Default)]
    struct Recorder {
        started: usize,
    }
    impl Launch for Recorder {
        fn claim(&mut self, key: &str) -> Result<u64, ClaimError> {
            assert_eq!(key, "sample-project:EXAMPLE");
            Ok(7)
        }

        fn start(
            &mut self,
            card: &Value,
            brief: &str,
            claims: &BTreeMap<String, u64>,
        ) -> Result<Value, String> {
            assert_eq!(card["feeder_writer_leg"], "second-leg");
            assert_eq!(claims["sample-project:EXAMPLE"], 7);
            assert!(brief.contains("exclude the second-family writer family"));
            self.started += 1;
            Ok(json!({"run_id":"run-fixture","status":"running"}))
        }

        fn release(&mut self, _: &str, _: u64) -> Result<(), String> {
            panic!("an admitted writer retains its claim");
        }
    }
    let live = fleet(POLICY);
    let policy = runtime::load_policy(&live.options.policy).unwrap();
    let tasks = json!({"items":[{"key":"sample-project:EXAMPLE","state":"open","files":["src/example.rs"]}]});
    let batch = pick_batch(&tasks, &[], &policy);
    let selected = writer_order::select(
        &policy.writer_models,
        |budget| {
            if budget.model == writer_order::native_model() {
                writer_order::Quota::Fresh(10.0)
            } else {
                writer_order::Quota::Fresh(90.0)
            }
        },
        |family| {
            (live.options.writer_route)(
                &live.env,
                &live.options.repo,
                &batch,
                policy.estimate_tokens,
                family,
            )
        },
    );
    let facts = HostFacts {
        quota_remaining_percent: None,
        ..live_facts("fixture-worker", 0, 20_000_000_000)
    };
    let mut launch = Recorder::default();
    let row = workflow::tick_with_writer(
        &tasks,
        &[],
        &facts,
        &policy,
        "fixture rules",
        live.options.repo.to_str().unwrap(),
        live.dir.path().to_str().unwrap(),
        false,
        &mut launch,
        selected.writer.as_ref(),
    );
    assert_eq!(launch.started, 1, "{row}");
    assert_eq!(row["started"][0]["run"]["run_id"], "run-fixture");
}

/// A local native reading does not hide a secondary pool published by the center.
#[test]
fn writer_order_uses_center_quota_beside_the_native_local_reader() {
    let mut live = fleet(POLICY);
    live.options.local_quota = |_, _| {
        Ok(json!([
            {"provider":"codex","window_key":"weekly","remaining_percentage":10,"created_at":TICK}
        ]))
    };
    let center = live.dir.path().join("quota-facts.json");
    fs::write(&center, json!({"observed_at":TICK,"rows":[
        {"provider":"second-pool","window_key":"weekly","remaining_percentage":31,"created_at":TICK}
    ]}).to_string()).unwrap();
    live.env.insert(
        "PLANGRAPH_QUOTA_FACTS".into(),
        center.to_string_lossy().into(),
    );
    let row = live.decide();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["writer_selection"]["chosen_model"], "fixture-second");
}
