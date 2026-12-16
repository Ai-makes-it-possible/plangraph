use saphyr::{LoadableYamlNode, Yaml};
use serde_json::Value;
use std::{fs, path::Path};

fn read(path: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path),
    )
    .unwrap()
}

#[test]
fn model_tier_can_override_every_provider_tier() {
    let schema: Value = serde_json::from_str(&read("catalog/ai-registry.schema.json")).unwrap();
    let defs = &schema["$defs"];
    assert_eq!(
        defs["model"]["properties"]["tier"]["enum"],
        defs["provider"]["properties"]["tier"]["enum"]
    );
}

#[test]
fn all_direct_cohere_deployments_drop_the_unsupported_strict_flag() {
    let config = read("deploy/omniroute/clients/litellm/config.yaml");
    let docs = Yaml::load_from_str(&config).unwrap();
    let entries = docs[0]
        .as_mapping_get("model_list")
        .unwrap()
        .as_sequence()
        .unwrap();
    let mut found = 0;
    for entry in entries {
        let params = entry.as_mapping_get("litellm_params").unwrap();
        let model = params
            .as_mapping_get("model")
            .and_then(Yaml::as_str)
            .unwrap();
        if model.starts_with("cohere/") {
            found += 1;
            assert!(
                params
                    .as_mapping_get("additional_drop_params")
                    .and_then(Yaml::as_sequence)
                    .is_some_and(|args| args.iter().any(|arg| arg.as_str() == Some("strict"))),
                "{entry:?}"
            );
        }
    }
    assert!(found > 0);
}

#[test]
fn manual_fallback_guide_matches_the_configured_groups() {
    let config_path = "deploy/omniroute/clients/litellm/config.yaml";
    let config = read(config_path);
    for label in ["# Run:", "# Test:"] {
        assert!(config
            .lines()
            .find(|line| line.starts_with(label))
            .unwrap()
            .contains(config_path));
    }
    let guide = read("deploy/omniroute/clients/models.md");
    assert!(guide.contains("paid LiteLLM groups are curated separately"));
    let opencode = read("deploy/omniroute/clients/opencode.jsonc");
    let models = opencode
        .split_once("// AUTOOS-MANAGED-START litellm")
        .unwrap()
        .1
        .split_once("// AUTOOS-MANAGED-END litellm")
        .unwrap()
        .0;
    let docs = Yaml::load_from_str(&config).unwrap();
    let entries = docs[0]
        .as_mapping_get("model_list")
        .unwrap()
        .as_sequence()
        .unwrap();
    let live_names: Vec<_> = entries
        .iter()
        .map(|entry| {
            entry
                .as_mapping_get("model_name")
                .and_then(Yaml::as_str)
                .unwrap()
        })
        .collect();
    for line in models.lines().filter(|line| line.contains("\"modelID\"")) {
        let (_, field) = line.split_once("\"modelID\": \"").unwrap();
        let (model, _) = field.split_once('"').unwrap();
        assert!(live_names.contains(&model), "{model}");
    }
    assert!(!config.contains("OpenRouter is off entirely"));
    assert!(!config.contains("DSBACK 2026-09-28 re-added the block"));
    assert!(!config.contains("ovh-qwen3.8-27b is a managed tier once more"));
}

#[test]
fn paid_orchestrator_documents_the_shared_deployment_strategy() {
    let config = read("deploy/omniroute/clients/litellm/config.yaml");
    let doc = Yaml::load_from_str(&config).unwrap();
    let settings = doc[0].as_mapping_get("router_settings").unwrap();
    let strategy = settings
        .as_mapping_get("routing_strategy")
        .unwrap()
        .as_str()
        .unwrap();
    let text = config.split_once("# ── l1-orchestrator-paid:").unwrap().1;
    let note = text
        .split_once("  - model_name: l1-orchestrator-paid")
        .unwrap()
        .0;
    assert!(note.contains(strategy));
    assert!(note.contains("same model name"));
    assert!(!config.contains("tried in listed order"));
}

#[test]
fn opencode_l2_seat_documents_the_current_gateway_window_and_privacy() {
    let opencode = read("deploy/omniroute/clients/opencode.jsonc");
    let combos: Value = serde_json::from_str(&read("deploy/omniroute/combos.json")).unwrap();
    let registry: Value = serde_json::from_str(&read("catalog/ai-registry.json")).unwrap();
    let route = combos["combos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "l2-orchestrator")
        .unwrap();
    let worker = opencode
        .split_once("\"l2-worker\": {")
        .unwrap()
        .1
        .split_once("\"model\": \"omniroute/l2-orchestrator\"")
        .unwrap()
        .0;
    assert_eq!(
        route["models"],
        serde_json::json!(["bzl/deepseek/deepseek-v4-flash-0731free:free"])
    );
    assert_eq!(route["context"], "1M");
    assert_eq!(
        registry["models"]["deepseek/deepseek-v4-flash-0731free:free"]["context_advertised"],
        1_048_576
    );
    assert!(worker.contains("one eligible BazaarLink DeepSeek leg"));
    assert!(worker.contains("1,048,576 tokens"));
    let header = opencode.split_once("\"model\":").unwrap().0;
    assert!(header.contains("The declared contributor in l1-orchestrator-clean trains on prompts"));
    assert!(header.contains("Verify each eligible leg's training policy"));
}
