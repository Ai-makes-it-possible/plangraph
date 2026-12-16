use regex::RegexSet;

/// Check the versioned expressions consumed by the improvement evaluator.
#[test]
fn improvement_gate_patterns_cover_exact_files_and_telemetry_subtrees() {
    let patterns: Vec<String> = serde_json::from_str(include_str!(
        "../../../src/plangraph/config/improve_protected_paths.json"
    ))
    .unwrap();
    let protected = RegexSet::new(patterns).unwrap();
    for path in [
        "tools/bench_gate.py",
        "tools/bench_gate_runner.py",
        "src/plangraph/spawner/served_telemetry.py",
        "rust/pg-telemetry/src/main.rs",
        "rust/worker-core/src/host_metrics.rs",
    ] {
        assert!(protected.is_match(path), "expected protection for {path}");
    }
    for path in [
        "src/plangraph/spawner/served_telemetry.py.example",
        "rust/pg-telemetry-extra/src/main.rs",
        "rust/worker-core/src/host_metrics.rs.example",
    ] {
        assert!(
            !protected.is_match(path),
            "unexpected protection for {path}"
        );
    }
}
