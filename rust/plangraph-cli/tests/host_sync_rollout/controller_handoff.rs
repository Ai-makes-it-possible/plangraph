//! The candidate CLI's side of the handoff, driven as a parent CLI drives it.
use super::*;

/// An installed candidate CLI release and the request envelope a parent sends for it.
fn candidate_release() -> (Fixture, Value) {
    let mut fixture = Fixture::new();
    super::timer_canary::candidate_cli_with_hook(&mut fixture, "plangraph");
    let installed = fixture.run();
    assert!(installed.status.success(), "{installed:?}");
    let record = fixture
        .home
        .join(".local/state/plangraph/release-built-tree.json");
    let release: Value = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
    let row = &release["binaries"]["plangraph"];
    let request = json!({
        "schema": 1, "repo": fixture.repo.canonicalize().unwrap(), "home": fixture.home,
        "head": fixture.tip, "release_digest": row["release_stamp"],
        "executable_digest": row["sha256"], "keeper": false,
    });
    (fixture, request)
}

/// Send one operation to the installed candidate CLI.
fn send(fixture: &Fixture, mut request: Value, operation: Value, python: &str) -> Output {
    request["operation"] = operation;
    let input = fixture.temp.path().join("request.json");
    fs::write(&input, request.to_string()).unwrap();
    Command::new(fixture.home.join(".local/bin/plangraph"))
        .env_clear()
        .env("HOME", &fixture.home)
        .env("PATH", &fixture.tools)
        .env("PG_SPAWND_PYTHON", fixture.tools.join(python))
        .current_dir(fixture.temp.path())
        .args(["host-sync", "--candidate-release-v1"])
        .arg(&input)
        .arg(fixture.temp.path().join("reply.json"))
        .output()
        .unwrap()
}

/// The candidate's own readback, with no handoff before it, requires the controller CLI row.
#[test]
fn candidate_readback_requires_the_controller_cli_artifact() {
    let (fixture, request) = candidate_release();
    let verify = || {
        send(
            &fixture,
            request.clone(),
            json!({"Verify": "Full"}),
            "family-python",
        )
    };
    let whole = verify();
    assert!(whole.status.success(), "{whole:?}");

    let record = fixture
        .home
        .join(".local/state/plangraph/release-built-tree.json");
    let mut release: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let rows = release["binaries"].as_object_mut().unwrap();
    let row = rows.remove("plangraph").unwrap();
    rows.insert("renamed".into(), row);
    let bin = fixture.home.join(".local/bin");
    write_executable(
        bin.join("renamed"),
        fs::read(bin.join("plangraph")).unwrap(),
    );
    fs::write(&record, release.to_string()).unwrap();
    let refused = verify();
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("lacks the artifact plangraph"),
        "{refused:?}"
    );
}

/// A parent from the previous release asks for activation without running the controller
/// checks, so the candidate runs them and refuses before that parent can publish a receipt.
#[test]
fn an_older_parent_gets_the_controller_checks_from_the_candidate() {
    let (fixture, request) = candidate_release();
    let state = fixture.home.join(".local/state/plangraph");
    let staged = fixture.temp.path().join("staged");
    fs::create_dir(&staged).unwrap();
    let cli = fs::read(fixture.home.join(".local/bin/plangraph")).unwrap();
    write_executable(staged.join("plangraph"), cli);
    let record = fs::read(state.join("release-built-tree.json")).unwrap();
    fs::write(staged.join("release.json"), record).unwrap();
    let mut policy: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    policy["whoami"] = json!(["plangraph", "whoami"]);
    let default = fixture.home.join(".config/plangraph/host-sync.json");
    fs::create_dir_all(default.parent().unwrap()).unwrap();
    fs::write(default, policy.to_string()).unwrap();
    let lock = fs::File::create(state.join("host-rollout.plangraph-lock")).unwrap();
    lock.lock().unwrap();
    let journal = state.join("rollout-restore.json");
    let activate = |python: &str| {
        Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
        let _ = fs::remove_dir_all(journal.with_extension("files"));
        fs::create_dir(journal.with_extension("files")).unwrap();
        let saved = json!({
            "path": journal, "repo": request["repo"], "base": fixture.base,
            "sha": fixture.tip, "files": [], "reload": false,
        });
        fs::write(&journal, saved.to_string()).unwrap();
        let operation = json!({"Activate": {
            "staged": staged, "units": [], "snapshot": journal, "base": fixture.base,
            "host": "first", "carryover": {}, "profile": false,
        }});
        send(&fixture, request.clone(), operation, python)
    };
    let refused = |output: Output, reason: &str| {
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
    };

    refused(activate("absent-python"), "routing-policy required-seats");
    let shadow = fixture.tools.join("plangraph");
    write_executable(&shadow, "#!/bin/sh\necho stale controller\n");
    refused(
        activate("family-python"),
        "not the installed controller CLI",
    );
    fs::remove_file(&shadow).unwrap();
    std::os::unix::fs::symlink(fixture.home.join(".local/bin/plangraph"), &shadow).unwrap();
    let activated = activate("family-python");
    assert!(activated.status.success(), "{activated:?}");
}
