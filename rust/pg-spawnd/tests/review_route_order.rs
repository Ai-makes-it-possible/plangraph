//! D-7758 review order through the planner and seat launcher.
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
#[path = "review_route_order/seat_groups.rs"]
mod seat_groups;
const SONNET: &str = "claude-sonnet-5-5-high";
const MUSE: &str = "opencode-go-muse-ember";
const META_MUSE: &str = "opencode-meta-muse-ember";
const HYDROGEN: &str = "agy-gemini-4-hydrogen-high";

const ROUTE: &str = r#"
import json, os, sys
from plangraph.planner.legs import REVIEW_ORDER, routed_review_legs, spawnable_legs
from plangraph.planner.route_policy import DEFAULT_POLICY_PATH, RoutePolicy, load_route_policy
from plangraph.planner.routing import USABLE_FRACTION_PCT, plan_spawn

case = json.loads(sys.argv[1])
if case.get('without_meta'):
    os.environ.pop('META_API_KEY', None)
card = dict(estimate_tokens=1000)
card.update(case['card'])
if case.get('with_diff'):
    card['diff_ref'] = dict(repo=os.getcwd(), base='HEAD~1', head='HEAD')
policy = load_route_policy(DEFAULT_POLICY_PATH) if case.get('shipped') else RoutePolicy(banned_families=frozenset(case.get('banned', ())))
plan = plan_spawn(card, role='review', writer_families=tuple(case['writers']),
                  policy=policy, installed=lambda _: True, catalog_rows=(),
                  leg_reader=lambda key, **_: dict(state=case.get('unavailable_state', 'limited') if any(part in key for part in case['down']) else 'ok', evidence=None))
first = plan.first_leg
print(json.dumps(dict(
    first=None if first is None else dict(id=first.id, model=first.model, effort=first.effort),
    seats=[dict(id=l.id, family=l.family, fit=l.max_request_tokens * USABLE_FRACTION_PCT // 100)
           for l in plan.review_seats],
    legs=[dict(id=l.id, family=l.family, effort=l.effort, harness=l.harness, trains=l.trains_on_data) for l in plan.legs],
    coverage=plan.seat_coverage,
    registry=REVIEW_ORDER, probe=[l.id for l in routed_review_legs()],
    kimi=[l.id for l in spawnable_legs() if 'review' in l.roles and 'kimi' in l.model],
    skipped={s['leg']: s['reason'] for s in plan.skipped}, error=plan.error)))
"#;

fn python(script: &str, argument: &str) -> Value {
    let policy = test_python::cargo_binary("plangraph").expect("build the routing policy CLI");
    let output = test_python::command()
        .env("PLANGRAPH_BIN", policy)
        .env("META_API_KEY", "fixture-key")
        .env_remove("PLANGRAPH_ROUTE_POLICY")
        .args(["-c", script, argument])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Plan a review with selected quota keys limited.
fn route_with_limits(writer: &str, card: Value, down: &[&str]) -> Value {
    let case = json!({"writers":[writer], "card":card, "down":down});
    python(ROUTE, &case.to_string())
}

fn route(writer: &str, card: Value) -> Value {
    route_with_limits(writer, card, &[])
}

fn ids(rows: &Value) -> Vec<&str> {
    let rows = rows.as_array().unwrap();
    rows.iter().map(|row| row["id"].as_str().unwrap()).collect()
}

/// Check all eligible legs of these routes in order after the family and harness gates.
#[test]
fn full_review_routes_keep_their_admission_boundaries() {
    let cases = [
        ("openai", &[][..], "opencode-go-muse-ember agy-gemini-4-hydrogen-high claude-sonnet-5-5-high opencode-go-deepseek-v4-flash mimo-v2.6-pro opencode-deepseek-v4.1-flash-free mimo-v2.6-flash opencode-go-subq-savant agy-gemini-4-argon-low agy-gemini-4-argon-medium"),
        ("gemini", &[][..], "opencode-go-muse-ember claude-sonnet-5-5-high opencode-go-deepseek-v4-flash gpt-6.2-sol-medium mimo-v2.6-pro opencode-deepseek-v4.1-flash-free mimo-v2.6-flash opencode-go-subq-savant cx-gpt-6-luna agy-gpt-oss-120b"),
        ("claude", &[][..], "opencode-go-muse-ember agy-gemini-4-hydrogen-high opencode-go-deepseek-v4-flash gpt-6.2-sol-medium mimo-v2.6-pro opencode-deepseek-v4.1-flash-free mimo-v2.6-flash opencode-go-subq-savant cx-gpt-6-luna agy-gpt-oss-120b agy-gemini-4-argon-low agy-gemini-4-argon-medium"),
        ("claude", &["deepseek"][..], "opencode-go-muse-ember agy-gemini-4-hydrogen-high gpt-6.2-sol-medium mimo-v2.6-pro mimo-v2.6-flash opencode-go-subq-savant cx-gpt-6-luna agy-gpt-oss-120b agy-gemini-4-argon-low agy-gemini-4-argon-medium"),
    ];
    let registry = "opencode-go-muse-ember opencode-meta-muse-ember agy-gemini-4-hydrogen-high \
                    claude-sonnet-5-5-high opencode-go-deepseek-v4-flash gpt-6.2-sol-medium mimo-v2.6-pro \
                    opencode-deepseek-v4.1-flash-free agy-gemini-4-neon-medium agy-claude-sonnet-5-5-high \
                    agy-claude-opus-5-5-high mimo-v2.6-flash agy-gemini-4-argon-low agy-gemini-4-argon-medium \
                    opencode-go-subq-savant";
    let registry: Vec<_> = registry.split_whitespace().collect();
    for (writer, banned, order) in cases {
        let case = json!({"writers":[writer],"card":{},"down":[],"with_diff":true,
                          "without_meta":true,"banned":banned});
        let plan = python(ROUTE, &case.to_string());
        assert_eq!(plan["registry"], json!(registry));
        let probed: Vec<_> = registry
            .iter()
            .copied()
            .filter(|id| ![META_MUSE, "agy-gemini-4-neon-medium"].contains(id))
            .collect();
        assert_eq!(plan["probe"], json!(probed));
        assert_eq!(plan["kimi"], json!([]));
        assert_eq!(
            ids(&plan["legs"]),
            order.split_whitespace().collect::<Vec<_>>(),
            "{plan}"
        );
        for leg in plan["legs"].as_array().unwrap() {
            match leg["id"].as_str().unwrap() {
                "gpt-6.2-sol-medium" => assert_eq!(
                    (&leg["harness"], &leg["effort"]),
                    (&json!("codex"), &json!("medium"))
                ),
                SONNET | HYDROGEN => assert_eq!(leg["effort"], "high"),
                "agy-gemini-4-argon-low" => assert_eq!(leg["effort"], "low"),
                "agy-gemini-4-argon-medium" | "cx-gpt-6-luna" => {
                    assert_eq!(leg["effort"], "medium")
                }
                _ => assert!(leg["effort"].is_null(), "{leg}"),
            }
        }
    }
}

/// Check the review order after fencing each writer family.
#[test]
fn admitted_review_prefix_and_writer_fences() {
    for (writer, excluded, prefix) in [
        ("openai", "gpt", vec![MUSE, META_MUSE, HYDROGEN, SONNET]),
        ("claude", "claude", vec![MUSE, META_MUSE, HYDROGEN]),
        ("gemini", "gemini", vec![MUSE, META_MUSE, SONNET]),
        ("mimo", "mimo", vec![MUSE, META_MUSE, HYDROGEN, SONNET]),
    ] {
        let plan = route(writer, json!({}));
        assert!(ids(&plan["legs"]).starts_with(&prefix), "{plan}");
        assert_eq!(ids(&plan["seats"]), [MUSE], "{plan}");
        assert!(plan["legs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|leg| leg["family"] != excluded));
        assert!(plan["error"].is_null(), "{plan}");
    }
    let pinned = python(
        ROUTE,
        &json!({"writers":["claude"], "with_diff":true, "down":[],
            "card":{"witness_required":true, "estimate_tokens":20000}})
        .to_string(),
    );
    assert!(ids(&pinned["legs"]).starts_with(&[
        MUSE,
        META_MUSE,
        HYDROGEN,
        "opencode-go-deepseek-v4-flash"
    ]));
    assert_eq!(ids(&pinned["seats"]), [MUSE]);
    assert!(
        pinned["legs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|leg| leg["id"] == "gpt-6.2-sol-medium" && leg["harness"] == "codex"),
        "{pinned}"
    );
    for writer in ["gpt", "openai"] {
        let plan = python(
            ROUTE,
            &json!({"writers":[writer], "with_diff":true, "down":[],
                "card":{"witness_required":true}})
            .to_string(),
        );
        assert!(plan["legs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|leg| leg["family"] != "gpt"));
        assert!(plan["seats"]
            .as_array()
            .unwrap()
            .iter()
            .all(|leg| leg["family"] != "gpt"));
    }
    let qwen = route_with_limits("qwen", json!({}), &["gpt-6.2-sol-medium", "hydrogen"]);
    assert_eq!(qwen["first"]["id"], MUSE, "{qwen}");
    assert_eq!(ids(&qwen["seats"]), [MUSE], "{qwen}");
}

/// D-7461 keeps an independent seat for high reviews and for ordinary quota fallbacks.
#[test]
fn high_and_quota_limited_reviews_keep_one_independent_seat() {
    for (writer, family, keeper_family, card, down) in [
        ("qwen", "qwen", "alibaba", json!({"risk":"high"}), &[][..]),
        ("gpt", "gpt", "openai", json!({"risk":"high"}), &[][..]),
        (
            "claude",
            "claude",
            "anthropic",
            json!({}),
            &["hydrogen"][..],
        ),
        (
            "gemini",
            "gemini",
            "google",
            json!({}),
            &["sol-medium", "hydrogen"][..],
        ),
        (
            "deepseek",
            "deepseek",
            "deepseek",
            json!({}),
            &["sol-medium", "hydrogen"][..],
        ),
    ] {
        let plan = route_with_limits(writer, card, down);
        assert!(plan["error"].is_null(), "{plan}");
        assert_eq!(ids(&plan["seats"]), [MUSE], "{plan}");
        assert_eq!(
            plan["coverage"],
            json!([{"leg": MUSE, "covers": [keeper_family]}])
        );
        assert!(plan["legs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|leg| leg["family"] != family));
    }
}

/// Haiku remains outside the automatic route even when the preferred providers cannot serve.
#[test]
fn review_quota_fallback_uses_sonnet_and_not_haiku() {
    let card = json!({"witness_required":true});
    let default = route("mimo", card.clone());
    let fallback = route_with_limits(
        "mimo",
        card,
        &[
            "muse-ember",
            "subq-savant",
            "go/deepseek",
            "sol-medium",
            "hydrogen",
        ],
    );
    assert_eq!(ids(&fallback["seats"]), [SONNET], "{fallback}");
    assert!(fallback["error"].is_null(), "{fallback}");
    for plan in [default, fallback] {
        assert!(!ids(&plan["legs"]).contains(&"claude-haiku-5.5"), "{plan}");
    }
}

/// Check both diff forms and the shipped policy at request-size boundaries.
#[test]
fn admitted_review_seat_fits_the_request_and_covers_the_writer() {
    for estimate in [1000, 20000, 100000, 110000, 110001, 300000] {
        for with_diff in [false, true] {
            let case = json!({"writers":["gpt"],"card":{"estimate_tokens":estimate},
                "down":[],"with_diff":with_diff,"shipped":true});
            let plan = python(ROUTE, &case.to_string());
            assert!(plan["error"].is_null(), "{plan}");
            assert_eq!(ids(&plan["seats"]), [MUSE], "{plan}");
            let seat = &plan["seats"][0];
            assert_ne!(seat["family"], "gpt", "{plan}");
            assert!(seat["fit"].as_u64().unwrap() >= estimate, "{plan}");
        }
    }
}

/// Exercise each quota fallback for ordinary cards.
#[test]
fn review_quota_fallback_keeps_muse_meta_gemini_sonnet_order() {
    let down = ["opencode-go/muse", "meta/muse", "hydrogen"];
    for (count, id) in [MUSE, META_MUSE, HYDROGEN, SONNET].into_iter().enumerate() {
        let plan = route_with_limits("gpt", json!({}), &down[..count]);
        assert_eq!(plan["first"]["id"], id, "{plan}");
        assert_eq!(ids(&plan["seats"]), [id], "{plan}");
        assert!(plan["error"].is_null(), "{plan}");
        if id == SONNET {
            assert_eq!(
                plan["first"],
                json!({"id":SONNET,"model":"claude-sonnet-5-6","effort":"high"})
            );
        }
    }
}

const DEEPSEEK: &str = "opencode-go-deepseek-v4-flash";
const SUBQ: &str = "opencode-go-subq-savant";
const CREDENTIAL_CASES: [(&str, &str, &str); 4] = [
    ("gpt", "openai", "secrets"),
    ("gpt", "openai", "auth"),
    ("claude", "anthropic", "secrets"),
    ("claude", "anthropic", "auth"),
];

/// A credential part asks for two independent families that both cover the writer.
#[test]
fn a_credential_card_gets_an_independent_pair() {
    for (writer, keeper_family, tag) in CREDENTIAL_CASES {
        let plan = route(writer, json!({"risk_tags":[tag]}));
        assert!(plan["error"].is_null(), "{plan}");
        assert_eq!(ids(&plan["seats"]), [MUSE, DEEPSEEK], "{plan}");
        assert_ne!(plan["seats"][0]["family"], plan["seats"][1]["family"]);
        assert_eq!(
            plan["coverage"],
            json!([{"leg": MUSE, "covers": [keeper_family]},
                   {"leg": DEEPSEEK, "covers": [keeper_family]}])
        );
        let legs = plan["legs"].as_array().unwrap();
        assert!(legs.iter().all(|leg| leg["family"] != writer), "{plan}");
        assert!(legs.iter().all(|leg| leg["trains"] == false), "{plan}");
    }
}

/// With one family left, a credential card is refused and never seats that family alone.
#[test]
fn a_credential_card_with_one_family_left_is_refused() {
    for (writer, _, tag) in CREDENTIAL_CASES {
        let card = json!({"risk_tags":[tag]});
        let mut banned: Vec<String> = route(writer, card.clone())["legs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|leg| leg["family"].as_str().unwrap().to_owned())
            .filter(|family| family != "muse")
            .collect();
        banned.extend(["claude", "gemini", "subq"].map(str::to_owned));
        let case = json!({"writers":[writer], "card":card, "down":[], "banned":banned});
        let plan = python(ROUTE, &case.to_string());
        let legs = plan["legs"].as_array().unwrap();
        assert!(!legs.is_empty(), "{plan}");
        assert!(legs.iter().all(|leg| leg["family"] == "muse"), "{plan}");
        assert_eq!(plan["error"], "two distinct review families unavailable");
        assert_eq!(plan["seats"], json!([]), "{plan}");
    }
}

/// High risk and a required witness alone still ask for one seat.
#[test]
fn high_and_witness_cards_without_a_credential_part_get_one_seat() {
    for writer in ["gpt", "claude"] {
        for card in [json!({"risk":"high"}), json!({"witness_required":true})] {
            let plan = route(writer, card);
            assert!(plan["error"].is_null(), "{plan}");
            assert_eq!(ids(&plan["seats"]), [MUSE], "{plan}");
        }
    }
}

/// The credential lock applies while either primary pool can still serve.
#[test]
fn credential_reviews_keep_the_claude_lock_and_training_fence() {
    for down in [&[][..], &["sol-medium"][..], &["hydrogen"][..]] {
        let plan = route_with_limits("gpt", json!({"risk_tags":["secrets"]}), down);
        assert_eq!(
            plan["skipped"][SONNET],
            "claude_requires_gpt_and_hydrogen_limits"
        );
        let legs = plan["legs"].as_array().unwrap();
        assert!(!legs.is_empty());
        assert!(legs
            .iter()
            .all(|leg| leg["trains"] == false && leg["family"] != "gpt"));
        let claude = route_with_limits("claude", json!({"risk_tags":["auth"]}), down);
        let legs = claude["legs"].as_array().unwrap();
        assert!(!legs.is_empty());
        assert!(legs
            .iter()
            .all(|leg| leg["trains"] == false && leg["family"] != "claude"));
    }
}

/// Preserve the second chain seat and the DeepSeek substitute when SubQ cannot serve.
#[test]
fn a_required_pair_card_gets_two_families() {
    for (writer, down, second) in [
        ("gpt-6.2-sol", &[][..], SUBQ),
        ("claude-sonnet-5-6", &[][..], SUBQ),
        ("gemini", &["subq-savant"][..], DEEPSEEK),
        ("subq", &[][..], DEEPSEEK),
    ] {
        let plan = route_with_limits(writer, json!({"required_review_pair":true}), down);
        assert_eq!(ids(&plan["seats"]), [MUSE, second], "{plan}");
        assert_ne!(plan["seats"][0]["family"], plan["seats"][1]["family"]);
        assert!(plan["error"].is_null(), "{plan}");
    }
}

/// Resolve the registered review leg with its native client missing.
#[test]
fn a_missing_codex_client_resolves_the_inline_opencode_sol_leg() {
    let leg = python(
        "import json\nfrom dataclasses import asdict\nfrom plangraph.planner.legs import REVIEW_GPT, resolve_harness, spawnable_legs\n\
         leg = next(l for l in spawnable_legs() if l.id == REVIEW_GPT)\n\
         print(json.dumps(asdict(resolve_harness(leg, lambda _: False).leg)))",
        "",
    );
    assert_eq!(leg["harness"], "opencode");
    assert_eq!(leg["model"], "omniroute/cx-gpt-6.2-sol-medium");
    assert_eq!(leg["harness_fallback"], "client_missing");
    assert_eq!(leg["tool_mode"], "inline-only");
}

#[test]
fn the_direct_sonnet_review_command_asks_for_high_effort() {
    let command = python(
        "import json, sys\nfrom plangraph.routing_support.clients import build_standalone_fallback_command\n\
         print(json.dumps(build_standalone_fallback_command('claude', 'p', sys.argv[1], role='review')))",
        "claude-sonnet-5-6",
    );
    let prefix = [
        "claude",
        "-p",
        "--model",
        "claude-sonnet-5-6",
        "--effort",
        "high",
    ];
    assert!(
        command
            .as_array()
            .unwrap()
            .starts_with(&prefix.map(Value::from)),
        "{command}"
    );
}

/// Keep failed Argon quota legs out of the admitted route and restore them after recovery.
#[test]
fn review_order_excludes_failed_probe_legs() {
    let mut case = json!({
        "writers": ["openai"], "card": {}, "down": ["gemini-4-argon"],
        "unavailable_state": "down", "without_meta": true
    });
    let failed = python(ROUTE, &case.to_string());
    case["down"] = json!([]);
    let recovered = python(ROUTE, &case.to_string());
    let recovered_ids = ids(&recovered["legs"]);
    assert_eq!(
        &recovered_ids[..4],
        [MUSE, HYDROGEN, SONNET, "opencode-go-deepseek-v4-flash"]
    );
    assert_eq!(
        ids(&failed["legs"]),
        recovered_ids
            .iter()
            .copied()
            .filter(|id| !id.contains("argon"))
            .collect::<Vec<_>>()
    );
    for id in ["agy-gemini-4-argon-low", "agy-gemini-4-argon-medium"] {
        assert!(recovered_ids.contains(&id), "{recovered}");
        assert_eq!(failed["skipped"][id], "down", "{failed}");
    }
}
