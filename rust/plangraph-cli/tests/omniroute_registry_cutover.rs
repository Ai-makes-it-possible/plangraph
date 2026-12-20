#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::Value;
use std::{fs, path::Path};

const REGISTRY: &str = include_str!("../../../catalog/ai-registry.json");
const LITELLM: &str = include_str!("../../../deploy/omniroute/clients/litellm/config.yaml");
const SPARK: &str = "spark-1.3-contributor";
const DIRECT: &str = "meta_api/muse-spark-1.3-contributor";
const ZEN: &str = "opencode-zen/muse-spark-1.3-contributor-free";
const PAID: &str = "l1-orchestrator-paid";

/// The active Codex policy names a model row and a direct OpenCode leg.
#[test]
fn codex_model_policy_names_a_defined_opencode_leg() {
    let registry: Value = serde_json::from_str(REGISTRY).unwrap();
    let opencode: Value = serde_json::from_str(include_str!(
        "../../../configuration/opencode/providers.json"
    ))
    .unwrap();
    let current = registry["providers"]["cx"]["model_policy"]["current"]
        .as_str()
        .expect("current Codex model");
    assert_eq!(registry["models"][current]["id"], current);
    let leg = &opencode["providers"]["omniroute"]["models"][format!("cx-{current}")];
    assert_eq!(
        leg["modelID"],
        format!("cx/{current}"),
        "undefined OpenCode leg for {current}"
    );
}

/// The current Codex leg heads the committed D-2148 writer order.
#[test]
fn committed_catalog_preserves_the_d2148_writer_order() {
    let registry: Value = serde_json::from_str(REGISTRY).unwrap();
    let current = registry["providers"]["cx"]["model_policy"]["current"]
        .as_str()
        .unwrap();
    let current_leg = format!("omniroute/cx-{current}");
    let order = registry["policy"]["writers"]["order"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["client"].as_str().unwrap(),
                row["model"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        order,
        [
            ("opencode", current_leg.as_str()),
            ("mimo", "mimo-v2.6-flash"),
            ("opencode", "omniroute/deepseek-direct-flash"),
            ("qoder", "qwen3.8-flash"),
        ]
    );
}

/// Run the registry's public renderer with an isolated registry or LiteLLM config.
fn render(surface: &str, registry: Option<&Path>, config: Option<&Path>) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut command = test_python::command();
    command
        .current_dir(root)
        .args(["tools/registry.py", "render", surface]);
    if let Some(path) = registry {
        command.arg("--registry").arg(path);
    }
    if let Some(path) = config {
        command.arg("--config").arg(path);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{surface}: {output:?}");
    output.stdout
}

/// Write a scratch registry for the real renderer to consume.
fn save(path: &Path, registry: &Value) {
    fs::write(path, serde_json::to_vec(registry).unwrap()).unwrap();
}

/// Check the retained providers, the separate OpenRouter gate and the five published surfaces.
#[test]
fn direct_spark_stays_omitted() {
    let registry: Value = serde_json::from_str(REGISTRY).unwrap();
    for provider in ["meta", "meta_api"] {
        let row = &registry["providers"][provider];
        assert_eq!(row["id"], provider);
        assert_eq!(row["available"], false, "{provider}");
        assert!(row.get("unavailable_until").is_none(), "{provider}");
    }
    let is_direct = |leg: &str| {
        leg.split_once('/').is_some_and(|(provider, _)| {
            matches!(provider, "meta" | "meta_api" | "meta-api" | "console-meta")
        })
    };
    for (id, route) in registry["routes"].as_object().unwrap() {
        for leg in route["legs"].as_array().unwrap() {
            assert!(!is_direct(leg.as_str().unwrap()), "{id}: {leg}");
        }
        if let Some(gates) = route["unavailable_legs"].as_object() {
            assert!(!gates.keys().any(|leg| is_direct(leg)), "{id}");
        }
    }
    assert_eq!(registry["routes"][SPARK]["legs"], serde_json::json!([ZEN]));
    assert_eq!(
        registry["routes"][SPARK]["unavailable_legs"][ZEN]["available"],
        false
    );
    assert_eq!(registry["routes"][PAID]["legs"], serde_json::json!([]));
    assert_eq!(
        registry["routes"]["l1-orchestrator-clean"]["unavailable_legs"]
            ["openrouter/meta/muse-spark-1.3-contributor"]["available"],
        false
    );
    let combos: Value = serde_json::from_slice(&render("omniroute", None, None)).unwrap();
    assert!(combos["omitted"]
        .as_array()
        .unwrap()
        .contains(&Value::from(SPARK)));
    assert!(!combos["combos"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["name"] == SPARK));
    let ide: Value = serde_json::from_slice(&render("ide", None, None)).unwrap();
    assert!(!ide["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == SPARK));
    let openhands: Value = serde_json::from_slice(&render("openhands", None, None)).unwrap();
    let profile = format!("omniroute-{SPARK}");
    let tiers = openhands["tiers"].as_array().unwrap();
    assert!(!tiers
        .iter()
        .any(|row| row["id"] == profile || row["id"] == SPARK));
    assert!(openhands["retired_ids"]
        .as_array()
        .unwrap()
        .contains(&Value::from(profile)));
    let litellm = String::from_utf8(render("litellm", None, None)).unwrap();
    assert!(!litellm.contains(&format!("AUTOOS-MANAGED-START {PAID}")));
    let guide = String::from_utf8(render("models-doc", None, None)).unwrap();
    let spark = guide
        .lines()
        .find(|row| row.starts_with(&format!("| `{SPARK}`")))
        .unwrap();
    assert!(spark.contains("~~opencode-zen `muse-spark-1.3-contributor-free`~~"));
    assert!(!spark.contains("meta_api"));
}

/// Compare render bytes when each kind of expiry is absent, past or future.
#[test]
fn registry_renders_ignore_expiry() {
    let mut baseline: Value = serde_json::from_str(REGISTRY).unwrap();
    let head = baseline["routes"]["l2-worker"]["legs"][0]
        .as_str()
        .unwrap()
        .to_owned();
    baseline["providers"]["cxa"]
        .as_object_mut()
        .unwrap()
        .remove("unavailable_until");
    baseline["routes"][SPARK]["unavailable_legs"][ZEN]
        .as_object_mut()
        .unwrap()
        .remove("unavailable_until");
    baseline["clients"]["agy"]
        .as_object_mut()
        .unwrap()
        .remove("unavailable_until");
    if let Some(gates) = baseline["routes"]["l2-worker"]["unavailable_legs"].as_object_mut() {
        gates.remove(&head);
    }
    let tmp = tempfile::tempdir().unwrap();
    let base_path = tmp.path().join("base.json");
    save(&base_path, &baseline);
    let variants = ["2000-01-01T00:00:00Z", "2099-01-01T00:00:00Z"].map(|expiry| {
        let mut registry = baseline.clone();
        registry["providers"]["cxa"]["unavailable_until"] = Value::from(expiry);
        registry["routes"][SPARK]["unavailable_legs"][ZEN]["unavailable_until"] =
            Value::from(expiry);
        registry["routes"]["l2-worker"]["unavailable_legs"][&head] =
            serde_json::json!({"unavailable_until": expiry});
        registry["clients"]["agy"]["unavailable_until"] = Value::from(expiry);
        let path = tmp.path().join(format!("{}.json", &expiry[..4]));
        save(&path, &registry);
        path
    });
    for surface in ["omniroute", "litellm", "ide", "openhands", "models-doc"] {
        let expected = render(surface, Some(&base_path), None);
        for path in &variants {
            assert_eq!(
                render(surface, Some(path), None),
                expected,
                "{surface}: {path:?}"
            );
        }
    }
}

/// Re-enable one direct leg in each independent positive control for the renderers.
#[test]
fn render_preserves_paid_markers_and_ide_surface() {
    let baseline: Value = serde_json::from_str(REGISTRY).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let registry_path = tmp.path().join("registry.json");
    let config_path = tmp.path().join("litellm.yaml");
    let anchor = "  # AUTOOS-MANAGED-END l1-orchestrator-free-only\n";
    assert!(LITELLM.contains(anchor));
    fs::write(
        &config_path,
        LITELLM.replacen(
            anchor,
            &format!("{anchor}\n  # AUTOOS-MANAGED-START {PAID}\n  # AUTOOS-MANAGED-END {PAID}\n"),
            1,
        ),
    )
    .unwrap();
    let mut paid = baseline.clone();
    paid["providers"]["meta_api"]["available"] = Value::Bool(true);
    paid["routes"][PAID]["legs"] = serde_json::json!([DIRECT]);
    save(&registry_path, &paid);
    let blocks =
        String::from_utf8(render("litellm", Some(&registry_path), Some(&config_path))).unwrap();
    let block = blocks
        .split_once(&format!("AUTOOS-MANAGED-START {PAID}"))
        .unwrap()
        .1
        .split_once(&format!("AUTOOS-MANAGED-END {PAID}"))
        .unwrap()
        .0;
    let provider = &baseline["providers"]["meta_api"];
    assert!(block.contains("model: openai/muse-spark-1.3-contributor"));
    assert!(block.contains(&format!(
        "api_base: {}",
        provider["api_base"].as_str().unwrap()
    )));
    assert!(block.contains("api_key: os.environ/META_API_KEY"));
    paid["routes"][PAID]["legs"] = serde_json::json!([]);
    save(&registry_path, &paid);
    let blocks =
        String::from_utf8(render("litellm", Some(&registry_path), Some(&config_path))).unwrap();
    assert!(!blocks.contains(&format!("AUTOOS-MANAGED-START {PAID}")));
    assert!(!blocks.contains(&format!("AUTOOS-MANAGED-END {PAID}")));

    let mut ide = baseline;
    ide["providers"]["meta_api"]["available"] = Value::Bool(true);
    let spark = &mut ide["routes"][SPARK];
    spark["legs"] = serde_json::json!([DIRECT, ZEN]);
    spark["unavailable_legs"]
        .as_object_mut()
        .unwrap()
        .remove(DIRECT);
    spark["surfaces"]["openhands"]["direct_profile"] = Value::Bool(true);
    save(&registry_path, &ide);
    let rendered: Value =
        serde_json::from_slice(&render("ide", Some(&registry_path), None)).unwrap();
    let row = rendered["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == SPARK)
        .unwrap();
    assert_eq!(
        row["surfaces"],
        serde_json::json!({"omniroute": ["opencode", "openhands"]})
    );
}
