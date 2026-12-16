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
