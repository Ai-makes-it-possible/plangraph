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

/// An older installed program stages the release without the backup. The candidate refuses it
/// on a keeper host before anything is installed, so no receipt is published.
#[test]
fn a_release_staged_without_the_keeper_backup_publishes_no_receipt() {
    let mut fixture = Fixture::new();
    super::timer_canary::candidate_cli_with_hook(&mut fixture, "plangraph");
    // The launcher settles on no backup as a worker; the candidate then reads the keeper role.
    let cargo = fixture.tools.join("cargo");
    fs::rename(&cargo, fixture.tools.join("base-cargo")).unwrap();
    write_executable(
        cargo,
        r#"#!/bin/sh
[ "$1" = metadata ] || printf 'keeper\n' > "$HOME/.config/plangraph/host-roles"
exec "$HOME/../tools/base-cargo" "$@"
"#,
    );
    let output = fixture.run();
    let shared = fixture.shared.join("example~fixture");
    let receipt = shared.join(format!("{}.first.good", fixture.tip));
    assert!(!receipt.exists(), "{output:?}");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("keeper_backup_required"), "{stderr}");
    assert!(!fixture.home.join(".local/bin/plangraph").exists());
}
