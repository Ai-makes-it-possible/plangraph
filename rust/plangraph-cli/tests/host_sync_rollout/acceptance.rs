//! Verify that host-sync watches the activated release across candidate gates.
use super::*;

#[cfg(target_os = "linux")]
#[test]
/// Both activation and a held-candidate tick schedule checks on the running release.
fn acceptance_checks_run_during_activation_and_with_a_held_tip() {
    use pg_worker_core::run::chain_record::{
        self, Common, Install, Item as ChainItem, Landing, LandingQueue, Receipt,
    };

    let mut fixture = Fixture::new();
    let git = |args: &[&str]| Fixture::git_at(&fixture.repo, args);
    let origin = fixture.temp.path().join("origin");
    let commit = |message: &str| {
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            message,
        ]);
        git(&["rev-parse", "HEAD"])
    };
    git(&["reset", "--keep", &fixture.tip]);
    fs::create_dir(fixture.repo.join("acceptance.d")).unwrap();
    for key in ["FIRST", "SECOND"] {
        fs::write(fixture.repo.join(format!("acceptance.d/{key}.toml")), format!(r#"
key = "fixture:{key}"
[[checks]]
point = "Probe answers"
live = {{ command = ["fixture-bin", "ready"], expected = "ready", timeout_secs = 2, computers = ["first"] }}
"#)).unwrap();
    }
    let active = commit("acceptance checks");
    Fixture::git_at(
        &origin,
        &["fetch", "-q", fixture.repo.to_str().unwrap(), "main:main"],
    );
    git(&["reset", "--keep", &fixture.base]);
    fixture.tip = active.clone();
    fixture.checks(Some("success"));
    fixture.config = fixture.home.join(".config/plangraph/host-sync.json");
    fs::create_dir_all(fixture.config.parent().unwrap()).unwrap();
    fixture.configure("first", "first");
    let cargo = fixture.tools.join("cargo");
    let script = fs::read_to_string(&cargo).unwrap().replace(
        "chmod 755",
        "/usr/bin/cp /usr/bin/printf \"$CARGO_TARGET_DIR/release/fixture-bin\"\n  chmod 755",
    );
    write_executable(cargo, script);
    let state = fixture.home.join(".local/state/plangraph");
    let record = |key: &str, writer: &str, number| {
        let time = "2026-01-01T00:00:00Z";
        fs::create_dir_all(state.join("runs").join(writer)).unwrap();
        let landing = Receipt {
            common: Common {
                schema: 1,
                attempt: 1,
                batch_id: writer.into(),
                writer_run_id: writer.into(),
                repository: "example/fixture".into(),
                items: vec![ChainItem {
                    key: format!("fixture:{key}"),
                    revision: active.clone(),
                }],
                time: time.parse().unwrap(),
                state: "merged".into(),
                reason: None,
            },
            detail: LandingQueue {
                landing: Landing {
                    number,
                    reviewed_head: active.clone(),
                    merge_run_id: Some(number.to_string()),
                    merge_commit: Some(active.clone()),
                    merge_time: Some(time.parse().unwrap()),
                    since: time.parse().unwrap(),
                },
            },
        };
        chain_record::write(&state, &landing).unwrap();
    };
    let installed = |writer| {
        chain_record::read::<Install>(&state, writer)
            .unwrap()
            .unwrap()
            .detail
            .entries
            .remove(0)
    };
    record("FIRST", "run-first", 1);
    let activation = fixture.run();
    assert!(activation.status.success(), "{activation:?}");
    let first = installed("run-first");
    assert!(first.watch_start_ms().is_some());
    let readback = fixture.command_with(
        &[("PLANGRAPH_RELEASE_ARTIFACT_RECEIPT", "1")],
        &[
            "host-sync",
            "--check-release",
            fixture.repo.to_str().unwrap(),
            &active,
        ],
    );
    assert!(readback.status.success(), "{readback:?}");
    let receipt: Value = serde_json::from_slice(&readback.stdout).unwrap();
    assert_eq!(receipt["activation"]["repository"], "example/fixture");
    assert_eq!(receipt["activation"]["computer"], "first");
    let published = receipt["activation"]["published_at_ms"].as_u64().unwrap();
    let installed_at = receipt["installed_at_ms"].as_u64().unwrap();
    assert_eq!(
        first.activation,
        format!("activation-{published}-{installed_at}")
    );

    record("SECOND", "run-second", 2);
    fs::write(fixture.repo.join("held.md"), "fixture hold").unwrap();
    let held = commit("newer tip");
    Fixture::git_at(
        &origin,
        &["fetch", "-q", fixture.repo.to_str().unwrap(), "main:main"],
    );
    git(&["reset", "--keep", &active]);
    let shared = fixture.shared.join("example~fixture");
    fs::write(shared.join(format!("{held}.held")), "held").unwrap();
    let output = fixture.run();
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("held this Keeper schema change"),
        "{output:?}"
    );
    let second = installed("run-second");
    assert!(second.watch_start_ms().is_some());
    assert_eq!(
        (second.revision, second.activation),
        (active, first.activation)
    );
}
