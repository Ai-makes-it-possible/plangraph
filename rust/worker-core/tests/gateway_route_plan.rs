//! Replay the planner's eligibility inputs before ranking or seat selection.

use pg_worker_core::routing_policy::{project_candidates, LegTransportFacts};
use serde_json::{json, Value};

const NOW: f64 = 1_797_638_400.0;
const REVIEW: &[&str] = &["review"];

/// Build a resolved leg from the recorded role-specific fixture rows.
fn leg(id: &str, harness: &str, model: &str, roles: &[&str]) -> LegTransportFacts {
    LegTransportFacts::new(id, harness, harness, None, model, roles)
}

/// Build an OpenCode row serving review.
fn opencode(id: &str, model: &str) -> LegTransportFacts {
    leg(id, "opencode", model, REVIEW)
}

/// Compare candidate order without involving downstream ranking.
fn ids<'a>(rows: &[&'a LegTransportFacts]) -> Vec<&'a str> {
    rows.iter().map(|row| row.id()).collect()
}

/// Compare the exact disabled skip record the route reporter consumes.
fn disabled(id: &str, transport: &str) -> Value {
    let reason = format!("{transport} transport is permanently disabled");
    json!({
        "leg": id, "reason": format!("disabled: {reason}"),
        "code": "gateway_transport_disabled",
        "evidence": {"kind": "leg_disabled", "reason": reason},
    })
}

/// Default, installed and saved inputs use one transport policy, even with credentials.
#[test]
fn default_installed_and_stale_transport_reasons() {
    let catalog: Value =
        serde_json::from_str(include_str!("../../../catalog/ai-registry.json")).unwrap();
    let providers = &catalog["providers"];
    let vendor_model = catalog["routes"]["l1-orchestrator-clean"]["legs"][0]
        .as_str()
        .unwrap();
    let zen_model = catalog["routes"]["spark-1.3-contributor"]["legs"][0]
        .as_str()
        .unwrap();
    let defaults = [
        opencode(
            "opencode-console-muse-spark",
            "console-meta/muse-spark-1.3-contributor",
        ),
        leg(
            "opencode-meta-muse-ember",
            "opencode",
            "meta/muse-ember-1.1",
            &["review", "implement", "research"],
        ),
        opencode("opencode-go-muse-ember", "opencode-go/muse-ember-1.1-free"),
    ];
    let direct = &providers["meta_api"];
    let installed = [
        opencode(
            "gateway-alias",
            &format!(
                "{}/muse-spark-1.3-contributor",
                direct["model_prefix"].as_str().unwrap()
            ),
        ),
        LegTransportFacts::new(
            "credential-present",
            "opencode",
            "opencode",
            Some(direct["id"].as_str().unwrap()),
            "muse-spark-1.3-contributor",
            REVIEW,
        ),
        LegTransportFacts::new("native", " MuSe ", "launcher", None, "spark", REVIEW),
        LegTransportFacts::new(
            "native-executable",
            "custom",
            r"C:\bin\MUSE.EXE",
            None,
            "spark",
            REVIEW,
        ),
        opencode("zen", zen_model),
        opencode("vendor", vendor_model),
        LegTransportFacts::new(
            "resolved-vendor",
            "opencode",
            "opencode",
            Some(providers["openrouter"]["id"].as_str().unwrap()),
            vendor_model.split_once('/').unwrap().1,
            REVIEW,
        ),
        leg(
            "unrelated",
            "opencode-muse",
            "other/console-meta/spark",
            REVIEW,
        ),
        opencode("shared", "opencode-go/muse-ember-1.1-free"),
    ];
    let restored = [
        opencode("stale-meta", "meta_api/muse-spark-1.3-contributor")
            .with_disable(None, Some(NOW - 1.0)),
        leg("stale-muse", "muse", "spark", REVIEW),
        opencode("shared", vendor_model),
        opencode("stale-only", vendor_model),
    ];
    let result = project_candidates(&defaults, &installed, &restored, "review", NOW);
    assert_eq!(
        ids(&result.eligible),
        [
            "opencode-go-muse-ember",
            "zen",
            "vendor",
            "resolved-vendor",
            "unrelated",
            "shared"
        ]
    );
    let skips = serde_json::to_value(&result.skipped).unwrap();
    assert_eq!(
        skips,
        json!([
            disabled("opencode-console-muse-spark", "direct Meta API"),
            disabled("opencode-meta-muse-ember", "direct Meta API"),
            disabled("gateway-alias", "direct Meta API"),
            disabled("credential-present", "direct Meta API"),
            disabled("native", "native Muse CLI"),
            disabled("native-executable", "native Muse CLI"),
            disabled("stale-meta", "direct Meta API"),
            disabled("stale-muse", "native Muse CLI"),
            {"leg": "stale-only", "reason": "no current launch binding", "code": "stale_binding"},
        ])
    );
    let conflict = result.require_binding(&restored[2]).unwrap_err();
    assert_eq!(conflict.leg, "shared");
    assert_eq!(conflict.code, Some("conflicting_binding"));
    assert_eq!(
        result
            .require_binding(installed.last().unwrap())
            .unwrap()
            .id(),
        "shared"
    );
    assert_eq!(
        serde_json::to_value(result.require_binding(&restored[0]).unwrap_err()).unwrap(),
        disabled("stale-meta", "direct Meta API")
    );
}

/// Use the writer and repository-tool cases from the review route replay as downstream controls.
#[test]
fn eligible_role_order_and_expiry_match_planner() {
    let defaults = [
        leg(
            "cx-gpt-6.2-sol-medium",
            "codex",
            "gpt-6.2-sol-medium",
            REVIEW,
        ),
        opencode("opencode-go-muse-ember", "opencode-go/muse-ember-1.1-free"),
        opencode("opencode-go-qwen3.8-max", "opencode-go/qwen3.8-max"),
        opencode(
            "opencode-go-deepseek-v4-flash",
            "opencode-go/deepseek-v4.1-flash",
        ),
        opencode("mimo-v2.6-pro", "mimo/mimo-v2.6-pro"),
        leg(
            "implement",
            "opencode",
            "opencode-go/beam-free",
            &["implement"],
        )
        .with_disable(Some("implement hold"), None),
    ];
    let installed = [
        defaults[1]
            .clone()
            .with_disable(Some("operator hold"), Some(NOW)),
        opencode("direct", "meta/muse-ember-1.1").with_disable(Some("old hold"), Some(NOW)),
    ];
    let restored = [defaults[1].clone()];
    for (now, held) in [(NOW - 1.0, true), (NOW, false), (NOW + 1.0, false)] {
        let result = project_candidates(&defaults, &installed, &restored, "review", now);
        // The projection must carry the GPT writer and non-repository-tool row
        // through in order so the existing seat policy can make those exclusions.
        let mut expected = vec!["cx-gpt-6.2-sol-medium"];
        if !held {
            expected.push("opencode-go-muse-ember");
        }
        expected.extend([
            "opencode-go-qwen3.8-max",
            "opencode-go-deepseek-v4-flash",
            "mimo-v2.6-pro",
        ]);
        assert_eq!(ids(&result.eligible), expected, "clock {now}");
        let mut reasons = Vec::new();
        if held {
            reasons.push(json!({
                "leg": "opencode-go-muse-ember", "reason": "disabled: operator hold",
                "evidence": {"kind": "leg_disabled", "reason": "operator hold"},
            }));
        }
        reasons.push(disabled("direct", "direct Meta API"));
        assert_eq!(
            serde_json::to_value(&result.skipped).unwrap(),
            json!(reasons),
            "clock {now}"
        );
        assert_eq!(result.require_binding(&restored[0]).is_err(), held);
    }
    let result = project_candidates(&defaults, &installed, &restored, "implement", NOW);
    assert!(result.eligible.is_empty());
    assert_eq!(
        serde_json::to_value(&result.skipped).unwrap(),
        json!([{
            "leg": "implement", "reason": "disabled: implement hold",
            "evidence": {"kind": "leg_disabled", "reason": "implement hold"},
        }])
    );
}
