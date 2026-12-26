use super::*;
use crate::close_proof::{Item, LiveEvidence, Proofs};
use pg_worker_core::run::chain_record::{Answer, Common, ItemRevision, Landing};
use serde_json::json;
use std::cell::Cell;

const KEY: &str = "fixture:WATCH";
const PLAN: &str = r#"key = "fixture:WATCH"
[[checks]]
point = "Release reports ready"
live = { command = ["probe", "ready\n"], expected = "ready\n", timeout_secs = 2, computers = ["node-a"] }
"#;

/// Use the production tick's Git lookup, executable binding, atomic write and proof evaluation.
#[test]
fn a_merged_fixture_passes_after_two_ticks_on_one_activation() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    let state = root.path().join("state");
    let writer = "run-writer";
    fs::create_dir_all(state.join("runs").join(writer)).unwrap();
    fs::create_dir_all(repo.join("acceptance.d")).unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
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
    git(&["init", "-q"]);
    fs::write(repo.join("base"), "fixture\n").unwrap();
    commit("base");
    fs::write(repo.join("acceptance.d/WATCH.toml"), PLAN).unwrap();
    let merge = commit("squashed change");
    let time = "2026-12-26T16:00:00Z";
    let merged_ms = chrono::DateTime::parse_from_rfc3339(time)
        .unwrap()
        .timestamp_millis() as u64;
    let landing = ChainRecord {
        common: Common {
            schema: 1,
            attempt: 1,
            batch_id: writer.into(),
            writer_run_id: writer.into(),
            repository: "fixture/repo".into(),
            items: vec![ItemRevision {
                key: KEY.into(),
                revision: merge.clone(),
            }],
            time: time.into(),
            state: "merged".into(),
            reason: None,
        },
        step: LandingQueue(Landing {
            number: 1,
            reviewed_head: "b".repeat(40),
            merge_run_id: Some(1),
            merge_commit: Some(merge.clone()),
            merge_time: Some(time.into()),
            since: time.into(),
        }),
    };
    landing.write(&state).unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::copy("/usr/bin/printf", bin.join("probe")).unwrap();
    let binaries = json!({"probe": sha256_file(&bin.join("probe")).unwrap()});
    let time = Cell::new(merged_ms + 100);
    let release = Release {
        repo: &repo,
        repository: "fixture/repo",
        computer: "node-a",
        revision: &merge,
        activation: "activation-1".into(),
        activated_at_ms: merged_ms + 1,
        binaries: binaries.as_object().unwrap(),
        bin,
        deadline: Instant::now() + TICK_BUDGET,
        clock: &|| time.get(),
    };
    assert_eq!(release.run_due(&state, Some(KEY)).unwrap(), 1);
    let initial = ChainRecord::<Install>::read(&state, writer).unwrap();
    assert_eq!(
        initial.step.entries[0].answers["Release reports ready"]
            .latest
            .answer,
        Answer::Passed
    );
    assert_eq!(initial.step.entries[0].watch_end_ms, None);
    time.set(time.get() + 7_200_000);
    assert_eq!(release.run_due(&state, None).unwrap(), 1);
    let watched = ChainRecord::<Install>::read(&state, writer).unwrap();
    assert_eq!(watched.common.attempt, 2);
    assert_eq!(watched.step.entries[0].watch_end_ms, Some(time.get()));
    assert_eq!(release.run_due(&state, None).unwrap(), 0);
    let item = Item {
        key: KEY,
        kind: "lane",
        done: "Live: Release reports ready.",
        evidence_kinds: &[],
    };
    let plan = Acceptance::parse("WATCH", PLAN.as_bytes()).unwrap();
    let facts = Proofs {
        merged: true,
        ci_run: Some(1),
        reviewed: true,
        live: vec![LiveEvidence {
            receipt_computer: release.computer.into(),
            receipt_activation: release.activation.clone(),
            receipt_revision: merge.clone(),
            merge_commit: merge,
            merged_at_ms: merged_ms,
            observed_at_ms: time.get(),
            watch_secs: 7200,
            incident_during_watch: false,
            install: watched.step.entries[0].clone(),
        }],
        ..Proofs::default()
    };
    assert_eq!(facts.decide(&item, Some(&plan)), Ok(()));
}

/// The direct command loader refuses an interpreter script, even if it is indexed in a receipt.
#[test]
fn an_installed_script_is_not_a_native_probe() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("script");
    fs::write(&path, b"#!/bin/sh\nexit 0\n").unwrap();
    assert!(!native_binary(&path));
}
