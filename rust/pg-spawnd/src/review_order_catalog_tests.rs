use super::*;

#[test]
fn published_review_order_matches_catalog() {
    let catalog = include_str!("../../../catalog/ai-registry.json");
    let projection = include_str!("../../../src/plangraph/config/spawner-review-order.json");
    assert_eq!(render(catalog).unwrap(), projection.trim_end());
}

#[test]
fn preferred_order_keeps_both_sonnet_legs_when_another_leg_is_inserted() {
    let mut registry: Registry = serde_json::from_str(BUILTIN_CATALOG).unwrap();
    let expected = preferred_review_ids(&registry.policy)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert!(expected.iter().any(|id| id == "agy-claude-sonnet-5-5-high"));
    registry
        .policy
        .spawner_review_order
        .insert(1, Seat::Leg("fixture-leg".into()));
    assert_eq!(preferred_review_ids(&registry.policy), expected);
}

#[test]
fn registry_keeps_hydrogen_implementation_model_beside_helium_review_model() {
    let registry: Value = serde_json::from_str(BUILTIN_CATALOG).unwrap();
    for model in ["gemini-4-hydrogen-high", "gemini-helium-high"] {
        let entry = &registry["models"][model];
        assert_eq!(entry["id"], model);
        assert_eq!(entry["client_bound"], "agy");
    }
}

/// A missing or damaged packaged rank file falls back to the compiled catalog.
#[test]
fn review_order_load_recovers_unusable_package_data() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("review-order.json");
    for data in [None, Some("{"), Some(r#"{"native":{"ids":[]}}"#)] {
        if let Some(data) = data {
            std::fs::write(&path, data).unwrap();
        }
        let mut output = Vec::new();
        execute(&["--load".into(), path.display().to_string()], &mut output).unwrap();
        let policy: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(policy["native"]["ids"][0], "agy-gemini-helium-high");
        assert_eq!(policy["required"]["ids"][0], "opencode-go-muse-ember");
    }
}

/// Invalid catalog seats are omitted while complete neighbors stay available.
#[test]
fn review_catalog_omits_seats_with_missing_model_metadata() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("catalog.json");
    let mut registry: serde_json::Value =
        serde_json::from_str(include_str!("../../../catalog/ai-registry.json")).unwrap();
    let complete = registry["policy"]["spawner_seats"]["opencode-go-kimi-k3.1-pro"].clone();
    let mut broken = complete.clone();
    broken["model"] = serde_json::json!("opencode-go/fixture-absent");
    let mut malformed = complete.clone();
    malformed["roles"] = serde_json::json!(false);
    let mut provider = complete.clone();
    provider["model"] = serde_json::json!("fixture-provider/kimi-k3.1-pro");
    let mut incomplete = complete.clone();
    incomplete["model"] = serde_json::json!("opencode-go/fixture-incomplete");
    registry["models"]["fixture-incomplete"] = serde_json::json!({
        "family": "fixture", "context_advertised": 128000, "context_usable": {}
    });
    registry["policy"]["spawner_seats"]["fixture-absent"] = broken;
    registry["policy"]["spawner_seats"]["fixture-malformed"] = malformed;
    registry["policy"]["spawner_seats"]["fixture-provider"] = provider;
    registry["policy"]["spawner_seats"]["fixture-incomplete"] = incomplete;
    std::fs::write(&path, serde_json::to_vec(&registry).unwrap()).unwrap();
    let mut output = Vec::new();
    execute(
        &["--catalog".into(), path.display().to_string()],
        &mut output,
    )
    .unwrap();
    let filtered: serde_json::Value = serde_json::from_slice(&output).unwrap();
    let seats = &filtered["policy"]["spawner_seats"];
    assert_eq!(seats["opencode-go-kimi-k3.1-pro"], complete);
    for id in [
        "fixture-absent",
        "fixture-malformed",
        "fixture-provider",
        "fixture-incomplete",
    ] {
        assert!(seats.get(id).is_none(), "{id}");
    }
}

/// A catalog seat already present in the native policy retains its only probe position.
#[test]
fn review_probe_order_deduplicates_catalog_candidates() {
    let mut registry: Registry = serde_json::from_str(BUILTIN_CATALOG).unwrap();
    registry.policy.spawner_seats.insert(
        "opencode-go-muse-ember".into(),
        serde_json::json!({"roles": ["review"]}),
    );
    let projection = compile(&registry.policy).unwrap();
    let ids = projection.probe.ids;
    assert_eq!(
        ids.iter()
            .filter(|id| **id == "opencode-go-muse-ember")
            .count(),
        1
    );
    let position = |want| ids.iter().position(|id| *id == want).unwrap();
    assert!(position("opencode-go-kimi-k3.1-pro") < position("agy-gemini-4-argon-low"));
}

#[test]
fn policy_prioritizes_available_legs_and_preserves_required_slots() {
    let registry: Registry =
        serde_json::from_str(include_str!("../../../catalog/ai-registry.json")).unwrap();
    let policy = compile(&registry.policy).unwrap();
    let mut available = [
        "opencode-go-subq-savant",
        "opencode-go-muse-ember",
        "agy-gemini-helium-high",
    ];
    available.sort_by_key(|leg| policy.native.ranks[leg]);
    assert_eq!(
        available,
        [
            "agy-gemini-helium-high",
            "opencode-go-muse-ember",
            "opencode-go-subq-savant"
        ]
    );
    assert_eq!(
        policy.required.ids[..4],
        [
            "opencode-go-muse-ember",
            "opencode-meta-muse-ember",
            "opencode-go-subq-savant",
            "opencode-go-deepseek-v4-flash"
        ]
    );
    assert!(policy.native.unlisted + 1 < policy.native.ranks["agy-gemini-4-argon-low"]);
}
