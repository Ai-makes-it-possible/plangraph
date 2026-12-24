//! The rollout policy of a keeper host and the keeper backup binary.
use super::*;

/// A keeper host refuses a policy that leaves the backup out, before anything is installed.
#[test]
fn a_keeper_host_refuses_a_policy_without_the_keeper_backup() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let config = fixture.home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("host-roles"), "keeper\n").unwrap();
    let mut policy: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    policy["with_keeper_backup"] = json!(false);
    fs::write(&fixture.config, policy.to_string()).unwrap();
    let output = fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("keeper_backup_required"), "{stderr}");
    assert!(!fixture.home.join(".local/bin/fixture-bin").exists());
}
