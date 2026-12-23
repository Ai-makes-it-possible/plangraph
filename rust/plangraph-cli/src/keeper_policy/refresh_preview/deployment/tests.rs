//! Classify concrete duties using a pinned manifest and an enrolled registry.
use super::{duty_units, Classification, Duty, HostScope, Index};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[test]
fn classification_uses_concrete_units_and_complete_canonical_host_scope() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(path)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["init", "-qb", "main"]);
    fs::create_dir(path.join("deploy")).unwrap();
    fs::write(
        path.join("deploy/manifest.toml"),
        r#"
[[unit]]
name = "fixture"
files = ["fixture.service", "fixture-health.service"]
enable = "fixture.service"
hosts = ["keeper"]
first_run = "start fixture"

[[unit]]
name = "fixture-template"
files = ["fixture@.service"]
hosts = ["keeper"]
first_run = "start a fixture instance"

[[unit]]
name = "fixture-skipped"
files = ["skipped.service"]
not_deployed = "fixture wait"
"#,
    )
    .unwrap();
    git(&["add", "deploy"]);
    git(&["commit", "-qm", "fixture manifest"]);
    let registry = path.join("hosts.json");
    let example = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/schemas/examples/hosts.example.json");
    let mut data: Value = serde_json::from_slice(&fs::read(example).unwrap()).unwrap();
    data["hosts"][0]["env"]["PG_HOST_ROLES"] = json!("keeper");
    // A valid registered host can still be outside this project's enrollment.
    data["hosts"][1]["repos"]
        .as_object_mut()
        .unwrap()
        .remove("plangraph");
    let second = data["hosts"][1]["id"].as_str().unwrap().to_owned();
    fs::write(&registry, data.to_string()).unwrap();
    let changed = |unit: &str| ("M".to_owned(), format!("deploy/systemd/{unit}"));
    let paths = [
        changed("fixture.service"),
        changed("fixture@.service"),
        changed("skipped.service"),
    ];
    let skipped = &Index::at(path, "HEAD")
        .unwrap()
        .families_for(&paths[2].0, &paths[2].1)[0];
    assert_eq!(skipped.units, ["skipped.service"]);
    assert!(duty_units(skipped).next().is_none());
    let classify = |scope: &HostScope, live, non_runtime| {
        Classification::read(
            (path, "HEAD"),
            "plangraph",
            &paths,
            live,
            non_runtime,
            Some(&registry),
            scope,
        )
    };
    let mut scope = HostScope {
        named: vec!["code".into(), "DEVBOX".into()],
        parts: BTreeMap::new(),
    };
    let one = classify(&scope, false, false);
    assert_eq!(one.disposition, "pending", "{one:?}");
    assert_eq!(
        one.duties,
        BTreeSet::from([Duty {
            host: "code".into(),
            unit: "fixture.service".into()
        }])
    );
    assert_eq!(one.reason, None);
    scope.named.push(second.clone());
    assert_eq!(
        classify(&scope, false, false).reason,
        Some("deployment_hosts_unresolved")
    );
    assert_eq!(
        classify(&scope, true, false).reason,
        Some("deployment_hosts_unresolved; live_evidence_required")
    );
    let docs = classify(&scope, false, true);
    assert_eq!(docs.disposition, "nothing_to_deploy");
    assert!(docs.duties.is_empty());
    scope.named = vec!["no-such-host".into()];
    assert_eq!(classify(&scope, false, false).disposition, "unknown");

    scope.named.clear();
    scope
        .parts
        .insert("fixture-health.service".into(), vec![second]);
    let side_service = Classification::read(
        (path, "HEAD"),
        "plangraph",
        &[changed("fixture-health.service")],
        false,
        false,
        Some(&registry),
        &scope,
    );
    assert!(side_service.duties.is_empty());
    assert_eq!(side_service.reason, Some("deployment_hosts_unresolved"));
}
