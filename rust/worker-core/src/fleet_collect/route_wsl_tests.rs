use super::*;

/// Compare the endpoint, distribution and explicit Windows account for controller SSH.
#[test]
fn distinct_wsl_guests_can_share_a_windows_endpoint() {
    let state = tempfile::tempdir().unwrap();
    let mut local = entry(state.path(), "fern", "ssh");
    local["ssh_target"] = json!("fixture@windows-box");
    local["wsl_distro"] = json!("FixtureA");
    local["env"][CONTROLLER] = json!("cedar");
    let mut peer = entry(state.path(), "cedar", "ssh");
    peer["ssh_target"] = json!("fixture@WINDOWS-BOX.example.invalid.");
    peer["wsl_distro"] = json!("FixtureB");
    let distinct = registry(&[local.clone(), peer.clone()]);
    assert_eq!(controller(&distinct).unwrap().id, "cedar");

    peer["wsl_distro"] = json!("fixturea");
    peer["ssh_target"] = json!("FIXTURE@WINDOWS-BOX.example.invalid.");
    let same = registry(&[local.clone(), peer.clone()]);
    assert_eq!(refusal(&same).unwrap_err(), "refusing self SSH");

    peer["ssh_target"] = json!("other-fixture@WINDOWS-BOX.example.invalid.");
    let distinct_account = registry(&[local.clone(), peer.clone()]);
    assert_eq!(controller(&distinct_account).unwrap().id, "cedar");

    peer["ssh_target"] = json!("WINDOWS-BOX.example.invalid.");
    let implicit_account = registry(&[local.clone(), peer.clone()]);
    assert_eq!(refusal(&implicit_account).unwrap_err(), "refusing self SSH");

    peer["ssh_target"] = json!("fixture@CEDAR.localhost.");
    peer["wsl_distro"] = json!("FixtureB");
    let loopback_name = registry(&[local.clone(), peer.clone()]);
    assert_eq!(refusal(&loopback_name).unwrap_err(), "refusing self SSH");

    local["ssh_target"] = json!("127.0.0.1");
    peer["ssh_target"] = json!("127.0.0.1");
    peer["wsl_distro"] = json!("FixtureB");
    let loopback = registry(&[local, peer]);
    assert_eq!(refusal(&loopback).unwrap_err(), "refusing self SSH");
}
