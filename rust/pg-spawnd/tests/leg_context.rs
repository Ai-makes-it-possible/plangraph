#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::Value;
use std::path::Path;

fn compare_gateway_context(
    config: &serde_json::Value,
    models: &serde_json::Value,
) -> Result<(), String> {
    for model in models["data"].as_array().into_iter().flatten() {
        let Some(id) = model["id"].as_str() else {
            continue;
        };
        let Some(base) = ["cx/gpt-6.2-sol", "cx/gpt-6.2-astra"]
            .into_iter()
            .find(|base| id == *base || id.strip_prefix(base).is_some_and(|s| s.starts_with('-')))
        else {
            continue;
        };
        let key = base.replace('/', "-");
        let expected = &config["providers"]["omniroute"]["models"][key]["limit"]["context"];
        if model["context_length"] != *expected {
            return Err(format!(
                "{id}: gateway context {} != providers.json {expected}",
                model["context_length"]
            ));
        }
    }
    Ok(())
}

#[test]
fn gateway_context_drift_names_the_variant() {
    let config = serde_json::from_str(include_str!(
        "../../../configuration/opencode/providers.json"
    ))
    .unwrap();
    let id = "cx/gpt-6.2-sol-medium";
    let models = |context| serde_json::json!({"data":[{"id":id,"context_length":context}]});
    assert!(compare_gateway_context(&config, &models(1_000_000)).is_ok());
    assert!(compare_gateway_context(&config, &models(872_000))
        .unwrap_err()
        .contains(id));
}

#[test]
fn large_card_uses_leg_context_not_the_window_label() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = test_python::command()
        .current_dir(&root)
        .env("PYTHONPATH", root.join("src"))
        .args([
            "-c",
            r#"
from dataclasses import replace
from pathlib import Path
from plangraph.planner.routing import plan_spawn
from plangraph.planner.legs import DEFAULT_LEGS, LEAD_WRITER

leg = next(l for l in DEFAULT_LEGS if l.id == LEAD_WRITER)
small = replace(leg, id='small', windows=('128k', '256k', '1m'), max_request_tokens=262144)
card = {'estimate_tokens': 500000, 'window_class': '256k'}
plan = plan_spawn(card, role='implement', legs=(small, leg), catalog_rows=[],
                  leg_reader=lambda *a, **kw: dict(state='ok', evidence=None))
assert plan.first_leg == leg, (plan.error, plan.skipped)
small_skip = next(s for s in plan.skipped if s['leg'] == 'small')
assert small_skip['reason'] == 'max_request_tokens', small_skip
assert str(small.max_request_tokens) in small_skip['evidence']['error'], small_skip
assert sum(line.startswith('WINDOW_TOKENS =') for path in Path('src/plangraph/planner').glob('*.py')
           for line in path.read_text().splitlines()) == 1
"#,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Large research cards retain the eligible tool legs and keep Claude gated while Sol is up.
#[test]
fn research_admits_large_requests_with_muse_and_subq() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = test_python::command()
        .current_dir(&repo)
        .env_remove("PLANGRAPH_ROUTE_POLICY")
        .args([
            "-c",
            r#"
import json
from plangraph.planner.routing import plan_spawn
print(json.dumps([
    plan_spawn({'estimate_tokens': size}, role='research', catalog_rows=(),
               installed=lambda _: True,
               leg_reader=lambda *args, **kwargs: {'state': 'available', 'evidence': None}).to_dict()
    for size in (400_000, 850_000, 900_000)
]))
"#,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plans: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plans.len(), 3);
    for (size, plan) in [400_000, 850_000, 900_000].into_iter().zip(plans) {
        assert!(plan["error"].is_null(), "{size}: {plan}");
        assert_eq!(plan["first_leg"]["id"], "cx-gpt-6.2-sol-medium");
        let legs = plan["legs"].as_array().unwrap();
        for leg in legs {
            assert!(leg["roles"]
                .as_array()
                .unwrap()
                .contains(&Value::from("research")));
            assert!(leg["max_request_tokens"].as_u64().unwrap() >= size);
        }
        for id in [
            "agy-gemini-4-hydrogen-high",
            "agy-gemini-4-argon-medium",
            "opencode-go-deepseek-v4-flash",
            "opencode-go-muse-ember",
            "opencode-go-subq-savant",
        ] {
            assert!(legs.iter().any(|leg| leg["id"] == id), "{size}: {id}");
        }
        assert_eq!(legs.last().unwrap()["id"], "opencode-go-subq-savant");
        assert!(plan["skipped"].as_array().unwrap().iter().any(|skip| {
            skip["leg"] == "claude-sonnet-5-5-high"
                && skip["reason"] == "claude_requires_gpt_and_hydrogen_limits"
        }));
    }
}

/// The refusal CLI reports each excluded leg and its own reason in both output formats.
#[test]
fn research_route_refusal_preserves_per_leg_skips_in_json() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let state = tempfile::tempdir().unwrap();
    let output = test_python::command()
        .current_dir(&repo)
        // Exercise policy and context refusals with host client discovery disabled.
        .env("PLANGRAPH_OWN_HARNESS", "off")
        .env("PLANGRAPH_OMNIROUTE_LEG_STATE", "0")
        .env_remove("PLANGRAPH_ROUTE_POLICY")
        .env_remove("META_API_KEY")
        .env("PLANGRAPH_CATALOG_DB", state.path().join("catalog.sqlite"))
        .args(["-m", "plangraph.spawner.cli", "--state"])
        .arg(state.path())
        .args([
            "route",
            "--role",
            "research",
            "--json",
            "--card",
            r#"{"estimate_tokens":4500000}"#,
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    let error = result["error"].as_str().unwrap();
    for skip in [
        "skip agy-claude-opus-5-5-high: claude_requires_gpt_and_hydrogen_limits",
        "skip opencode-go-glm-5.3-flash: disabled: D-7190",
        "skip opencode-go-muse-ember: max_request_tokens",
        "skip opencode-go-subq-savant: max_request_tokens",
    ] {
        assert!(error.contains(skip), "{error}");
    }
    let stderr = String::from_utf8(output.stderr).unwrap();
    let refusal = stderr
        .lines()
        .filter(|line| {
            !(line.starts_with("Harness ") && line.ends_with(" is using PATH discovery"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(refusal, error);
}

/// Exercise writer admission with each primary serving, both limited, and every leg limited.
#[test]
fn default_writer_route_admits_claude_only_after_both_primary_providers_stop() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = test_python::command()
        .current_dir(&root)
        .env_remove("PLANGRAPH_ROUTE_POLICY")
        .env_remove("META_API_KEY")
        .args([
            "-c",
            r#"
import json
from plangraph.planner.legs import DEFAULT_LEGS, WRITER_ORDER
from plangraph.planner.routing import plan_spawn

def route(limited, *, hard=False):
    def read(model, **scope):
        return {'state': 'limited', 'evidence': {'status': 429}} if limited(model) else {
            'state': 'available', 'evidence': None}
    return [leg.id for leg in plan_spawn(
        {'estimate_tokens': 100, 'hard': hard}, role='implement', leg_reader=read,
        catalog_rows=(), installed=lambda _: True).legs]

sol = 'cx-gpt-6.2-sol-medium'
hydrogen = 'agy:gemini-4-hydrogen'
print(json.dumps({
    'order': WRITER_ORDER,
    'implement': [leg.id for leg in DEFAULT_LEGS if 'implement' in leg.roles],
    'registry': [leg.id for leg in DEFAULT_LEGS],
    'default': route(lambda _: False),
    'sol_limited': route(lambda leg: leg == sol),
    'hydrogen_limited': route(lambda leg: leg == hydrogen),
    'primaries_limited': route(lambda leg: leg in (sol, hydrogen)),
    'hard': route(lambda leg: leg in (sol, hydrogen), hard=True),
    'all_limited': route(lambda _: True),
}))
"#,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    let ids = |key: &str| -> Vec<&str> {
        result[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| id.as_str().unwrap())
            .collect()
    };
    let primary = "cx-gpt-6.2-sol-medium";
    let fallback = [
        "agy-claude-sonnet-5-5-high",
        "agy-claude-opus-5-5-high",
        "claude-sonnet-5-5-xhigh",
        "claude-sonnet-5-5-high",
    ];
    let remaining = [
        "cx-gpt-6.2-astra",
        "agy-gemini-4-hydrogen-high",
        "opencode-deepseek-v4.1-flash-free",
        "opencode-go-deepseek-v4-flash",
        "opencode-go-muse-ember",
    ];
    assert_eq!(
        ids("order"),
        [&[primary][..], fallback.as_slice(), remaining.as_slice()].concat()
    );
    assert_eq!(
        ids("implement"),
        [
            "opencode-deepseek-v4.1-flash-free",
            "opencode-glm-5.3-flash-free",
            "openrouter-free",
            primary,
            remaining[0],
            remaining[1],
            "opencode-flint-40b-free",
            "opencode-big-pickle",
            "mimo-v2.6-flash",
            "mimo-v2.6-pro",
            "omniroute-deepseek-flash",
            "omniroute-muse-spark",
            "opencode-go-beam-free",
            "opencode-go-glm-5.3-flash",
            remaining[3],
            remaining[4],
            "opencode-meta-muse-ember",
            "opencode-go-kimi-k3.1-pro",
            "deepseek",
        ]
    );
    for leg in [
        "deepseek",
        "openrouter-free",
        "mimo-v2.6-pro",
        "opencode-go-subq-savant",
    ] {
        assert!(ids("registry").contains(&leg));
    }
    for stage in ["default", "sol_limited", "hydrogen_limited"] {
        assert!(ids(stage).iter().all(|leg| !fallback.contains(leg)));
    }
    assert_eq!(
        ids("default"),
        [
            &[primary][..],
            &remaining,
            &[
                "openrouter-free",
                "mimo-v2.6-flash",
                "mimo-v2.6-pro",
                "omniroute-deepseek-flash",
                "omniroute-muse-spark",
                "opencode-go-kimi-k3.1-pro",
                "deepseek",
            ]
        ]
        .concat()
    );
    assert_eq!(
        ids("primaries_limited")[..3],
        [fallback[0], fallback[1], fallback[3]]
    );
    assert!(!ids("primaries_limited").contains(&fallback[2]));
    assert_eq!(ids("hard")[..4], fallback);
    assert!(ids("all_limited").is_empty());
}
