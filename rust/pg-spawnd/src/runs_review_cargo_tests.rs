use super::*;
use pg_worker_core::run::{group::Confinement, supervise::Config, supervisor::SupervisorCfg};

/// Run the real review finish hook with a reader that cannot supply host-wide evidence.
#[test]
fn native_review_reclaims_its_private_cargo_target_on_success_and_failure() {
    use std::os::unix::fs::MetadataExt;

    const FIXTURE: &str = "PG_REVIEW_REAP_FIXTURE_CHILD";
    if std::env::var_os(FIXTURE).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "runs::review_cargo_tests::native_review_reclaims_its_private_cargo_target_on_success_and_failure",
                "--nocapture",
            ])
            .env(FIXTURE, "1")
            .env("PG_PROCESS_INVENTORY", "reader")
            .env("PG_PROCESS_CWD_READER", dir.path().join("missing-reader"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        print!("{stdout}");
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let probe = pg_worker_core::disk_runtime::hygiene_references(
        std::time::Instant::now() + Duration::from_secs(2),
    );
    println!("host-wide hygiene probe: {}", probe.unwrap_err());
    for (exit, external, status) in [
        (Some(0), false, "completed"),
        (Some(0), false, "failed"),
        (Some(1), false, "failed"),
        (None, false, "failed"),
        (Some(1), true, "failed"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let runs = Runs::new(Arc::new(
            Supervisor::new(SupervisorCfg::new(Config {
                state_dir: dir.path().into(),
                confinement: Confinement::Plain,
                ..Config::default()
            }))
            .unwrap(),
        ));
        let unrelated = dir.path().join("shared-target");
        std::fs::create_dir(&unrelated).unwrap();
        std::fs::write(unrelated.join("keep"), "shared").unwrap();
        let mut target = None;
        let args = json!({"prompt":"fixture","card":{},"wait_seconds":10});
        let result = runs
            .spawn_using(
                dir.path(),
                args.as_object().unwrap(),
                "local",
                json!("review"),
                json!({"first_leg":{"harness":"claude","family":"anthropic"}}),
                |state, request| {
                    let scratch = state
                        .join("launch")
                        .join(request["run_id"].as_str().unwrap())
                        .join("plangraph-claude-review-fixture");
                    std::fs::create_dir_all(&scratch).unwrap();
                    let cargo = if external {
                        unrelated.clone()
                    } else {
                        scratch.join("cargo-target")
                    };
                    std::fs::create_dir_all(&cargo).unwrap();
                    std::fs::write(scratch.join("keep"), "adapter artifact").unwrap();
                    let argv = if let Some(exit) = exit {
                        let verdict = if status == "completed" { "VERDICT: PASS" } else { "no verdict" };
                        vec![
                            "/bin/sh".into(),
                            "-c".into(),
                            format!("dd if=/dev/zero of=\"$CARGO_TARGET_DIR/output\" bs=4096 count=4 2>/dev/null && stat -c '%b' \"$CARGO_TARGET_DIR/output\" && printf '%s\\n' '{verdict}' && exit {exit}"),
                        ]
                    } else {
                        std::fs::write(cargo.join("output"), vec![0; 16384]).unwrap();
                        vec![dir.path().join("missing-reviewer").display().to_string()]
                    };
                    target = Some((scratch.clone(), cargo.clone()));
                    Ok(crate::launch::LaunchSpec {
                        argv,
                        cwd: dir.path().into(),
                        env: [
                            ("CARGO_TARGET_DIR".into(), cargo.display().to_string()),
                            ("CLAUDE_CODE_TMPDIR".into(), scratch.display().to_string()),
                        ].into(),
                        stdin: Some("fixture".into()),
                        prompt: Some("fixture".into()),
                        warnings: None,
                        events: None,
                        max_request_tokens: None,
                        split_inline_diff: false,
                    })
                },
            )
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(result["status"], status, "{result}");
        assert_eq!(result["pid"].is_number(), exit.is_some(), "{result}");
        assert!(result["survivors"].is_null(), "{result}");
        if exit.is_some() && status == "failed" {
            assert_eq!(result["review_status"], "no_verdict", "{result}");
        }
        let (scratch, target) = target.unwrap();
        let before = exit.map_or(16384, |_| {
            result["stdout_tail"]
                .as_str()
                .unwrap()
                .lines()
                .next()
                .unwrap()
                .parse::<u64>()
                .unwrap()
                * 512
        });
        let after = std::fs::metadata(target.join("output")).map_or(0, |meta| meta.blocks() * 512);
        println!(
            "native review {status}: exit={}, survivors={}, events={}, allocated {before}B before exit, {after}B after terminal",
            result["exit_code"], result["survivors"], result["events"]
        );
        assert!(before >= 16384);
        assert_eq!(
            std::fs::read_to_string(scratch.join("keep")).unwrap(),
            "adapter artifact"
        );
        assert_eq!(
            std::fs::read_to_string(unrelated.join("keep")).unwrap(),
            "shared"
        );
        let keep = external || exit.is_none();
        assert_eq!(target.exists(), keep, "{result}");
        assert_eq!(after, if keep { before } else { 0 }, "{result}");
        let journal = dir.path().join("cleanup.ndjson");
        if keep {
            assert!(!journal.exists(), "{result}");
        } else {
            let journal = std::fs::read_to_string(journal).unwrap();
            assert!(journal.lines().any(|line| {
                let entry: Value = serde_json::from_str(line).unwrap();
                entry["event"] == "removed" && entry["rule"] == "reaped-review-cargo-target"
            }));
        }
        assert!(runs
            .supervisor
            .wait_finished(result["run_id"].as_str().unwrap(), Duration::from_secs(5)));
    }
}
