//! Verify the path boundary and partial retries against exact Git objects.
use super::{git, land};
use crate::keeper_policy::refresh_preview::claim_landings::{project as partition, spec_hint};
use serde_json::json;
use std::{
    fs,
    time::{Duration, Instant},
};

/// Compare spec and delivery paths, and reuse prior work outside the read deadline.
#[test]
fn spec_paths_are_partitioned_from_mixed_and_code_landings() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-qb", "main"]);
    let spec = land(
        repo,
        "demo:SPEC",
        &["docs/specs/a.md", "changelog.d/a.md", "docs-map.d/a.map"],
    );
    let mixed = land(repo, "demo:MIXED", &["docs/specs/b.md", "src/b.rs"]);
    let code = land(repo, "demo:CODE", &["docs/specs-other/c.md"]);
    let metadata = [
        "docs-map.d/policy",
        "docs-map.d/unmapped.json",
        "docs-map.d/sub/a.map",
        ".docs-map",
    ]
    .map(|path| land(repo, "demo:METADATA", &[path]));
    fs::remove_file(repo.join("src/b.rs")).unwrap();
    let deletion = land(repo, "demo:DELETE", &["docs/specs/d.md"]);
    git(
        repo,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "empty trailer",
            "-m",
            "Plan-Item: demo:EMPTY",
        ],
    );
    let empty = git(repo, &["rev-parse", "HEAD"]);
    let inputs = json!({
        "demo:SPEC": [{"sha": spec, "date": "today"}],
        "demo:MIXED": [{"sha": mixed}],
        "demo:CODE": [{"sha": code}],
        "demo:DELETE": [{"sha": deletion}],
        "demo:EMPTY": [{"sha": empty}],
        "demo:METADATA": metadata.map(|sha| json!({"sha": sha})),
    });
    let candidates = serde_json::from_value(inputs.clone()).unwrap();
    let before = partition(repo, candidates, Default::default(), Instant::now());
    assert!(before.known.is_empty());
    assert!(!before.complete);
    assert!(before.deliveries["demo:SPEC"].is_empty());
    let result = partition(
        repo,
        serde_json::from_value(inputs.clone()).unwrap(),
        before.known,
        Instant::now() + Duration::from_secs(4),
    );
    assert!(result.known[&spec].delivery_names().is_empty());
    assert_eq!(result.known[&mixed].delivery_names(), ["demo:MIXED"]);
    assert_eq!(
        spec_hint(&result.specs["demo:SPEC"]).unwrap(),
        format!("trailer only {}", &spec[..8])
    );
    assert!(result.deliveries["demo:SPEC"].is_empty());
    for key in ["demo:MIXED", "demo:CODE", "demo:DELETE", "demo:METADATA"] {
        assert_eq!(
            result.deliveries[key].len(),
            inputs[key].as_array().unwrap().len()
        );
    }
    assert!(result.deliveries["demo:EMPTY"].is_empty());
    assert_eq!(result.specs["demo:EMPTY"]["changed_paths"], json!([]));

    // An elapsed deadline must preserve observations without reporting unverified delivery.
    let partial = partition(
        repo,
        serde_json::from_value(inputs.clone()).unwrap(),
        [(spec.clone(), result.known[&spec].clone())].into(),
        Instant::now(),
    );
    assert!(partial.deliveries["demo:SPEC"].is_empty());
    assert_eq!(partial.known.len(), 1);
    assert!(!partial.complete);
    assert!(partial.deliveries["demo:MIXED"].is_empty());

    // A tight deadline must keep completed classifications and their original projection.
    let cached = partition(
        repo,
        serde_json::from_value(inputs).unwrap(),
        result.known.clone(),
        Instant::now(),
    );
    assert_eq!(cached.deliveries, result.deliveries);
    assert_eq!(cached.specs, result.specs);
    assert_eq!(cached.known, result.known);
}
