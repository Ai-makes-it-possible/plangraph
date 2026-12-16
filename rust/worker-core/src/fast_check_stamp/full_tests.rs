use super::*;

/// A locally planted report cannot substitute for evidence from the admitted runner.
#[test]
fn alpha_regression_local_full_stamp_requires_authority() {
    let (repo, _) = crate::testutil::repo();
    let root = repo.path();
    crate::testutil::write(root, POLICY_PATH, "{\"required_suites\":[\"rust\"]}\n");
    let head = crate::testutil::commit_all(root, "fixture policy");
    let tree = object_id(root, &format!("{head}^{{tree}}")).unwrap();
    let path = stamp_path(root, &head).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let config = tempfile::tempdir().unwrap();
    let registry_path = config.path().join("hosts.json");
    fs::write(
        &registry_path,
        include_str!("../../../../docs/schemas/examples/hosts.example.json"),
    )
    .unwrap();
    let registry = HostRegistry::load(&registry_path).unwrap();
    let host = &registry
        .hosts
        .iter()
        .find(|host| !host.inventory_only() && host.repo("plangraph").is_some())
        .unwrap()
        .id;
    let mut report = serde_json::json!({
        "version":1, "kind":"full", "source":"registered_host", "head":head,
        "tree":tree, "host":host, "run_id":"fixture-run", "job_id":"fixture-job",
        "finished_at":1,"exit":0,"required_suites":["rust"],
        "suites":[{"id":"rust","cases":1,"exit":0}]
    });
    let bytes = serde_json::to_vec(&report).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(verify_recorded_with_registry(root, &head, 2, &registry_path).is_err());
    let report_path = config.path().join("report.json");
    fs::write(&report_path, &bytes).unwrap();
    let expected = Expected {
        repo_id: "plangraph",
        head: &head,
        host,
        run_id: "fixture-run",
        job_id: "fixture-job",
        sha256: &format!("{:x}", Sha256::digest(&bytes)),
        now: 2,
    };
    publish(root, &registry_path, &expected, &report_path).unwrap();
    assert!(verify_recorded_with_registry(root, &head, 2, &registry_path).is_ok());
    report["suites"][0]["cases"] = serde_json::json!(2);
    fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
    assert!(
        verify_recorded_with_registry(root, &head, 2, &registry_path)
            .unwrap_err()
            .contains("SHA256 mismatch")
    );
}
