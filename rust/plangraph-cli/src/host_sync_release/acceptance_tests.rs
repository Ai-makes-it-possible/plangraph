use super::*;
use crate::close_proof::{Acceptance, LiveEvidence, Proofs};
use pg_worker_core::executable_test_support;
use pg_worker_core::run::chain_record::{Common, GoalAnswer, Item as ChainItem, Landing};
use serde_json::json;
use std::cell::Cell;
use std::process::Command;

const KEY: &str = "demo:LAMPS";
const PLAN: &str = r#"key = "demo:LAMPS"
[[checks]]
point = "Release reports ready"
live = { command = ["probe", "INPUT"], expected = "ready\n", timeout_secs = 2, computers = ["node-a"] }
"#;

/// Use the production tick's Git lookup, executable binding, atomic write and proof evaluation.
#[test]
fn a_merged_fixture_passes_after_two_ticks_on_one_activation() {
    fixture_watch(
        false,
        "a_merged_fixture_passes_after_two_ticks_on_one_activation",
        false,
        false,
    );
}

/// Drive the real watch through a changed probe result and publish its incident.
#[test]
fn a_failure_in_the_watch_raises_one_incident() {
    fixture_watch(
        true,
        "a_failure_in_the_watch_raises_one_incident",
        false,
        false,
    );
}

/// A late-arriving older record can extend an already completed short watch.
#[test]
fn close_proof_regression_host_watch_uses_all_landings() {
    fixture_watch(
        false,
        "close_proof_regression_host_watch_uses_all_landings",
        true,
        false,
    );
}

/// Later releases keep fitting in the chain receipt while an earlier proof is retained.
#[test]
fn many_releases_keep_the_current_and_last_proven_activation() {
    fixture_watch(false, "many_releases", false, true);
}

/// Run the same watched install to a passing or failing second probe.
fn fixture_watch(failed: bool, test: &str, longer: bool, many: bool) {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    let state = root.path().join("state");
    let writer = "run-writer";
    fs::create_dir_all(state.join("runs").join(writer)).unwrap();
    fs::create_dir_all(repo.join("acceptance.d")).unwrap();
    let answer = root.path().join("answer");
    fs::write(&answer, "ready\n").unwrap();
    let declarations = PLAN.replace("INPUT", answer.to_str().unwrap());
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
    let older = if longer {
        fs::create_dir_all(repo.join("deploy/systemd")).unwrap();
        fs::write(repo.join("deploy/systemd/pg-feeder.service"), "fixture\n").unwrap();
        Some(commit("older change to the feeder"))
    } else {
        None
    };
    fs::write(repo.join("acceptance.d/LAMPS.toml"), &declarations).unwrap();
    let merge = commit("squashed change");
    let time = "2026-12-26T16:00:00Z";
    let merged_ms = chrono::DateTime::parse_from_rfc3339(time)
        .unwrap()
        .timestamp_millis() as u64;
    let landing = Receipt {
        common: Common {
            schema: 1,
            attempt: 1,
            batch_id: writer.into(),
            writer_run_id: writer.into(),
            repository: "fixture/repo".into(),
            items: vec![ChainItem {
                key: KEY.into(),
                revision: merge.clone(),
            }],
            time: time.parse().unwrap(),
            state: "merged".into(),
            reason: None,
        },
        detail: LandingQueue {
            landing: Landing {
                number: 1,
                reviewed_head: "b".repeat(40),
                merge_run_id: Some(1.to_string()),
                merge_commit: Some(merge.clone()),
                merge_time: Some(time.parse().unwrap()),
                since: time.parse().unwrap(),
            },
        },
    };
    chain_record::write(&state, &landing).unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    executable_test_support::write_ready_executable(
        bin.join("probe"),
        fs::read("/usr/bin/cat").unwrap(),
    );
    let binaries = json!({"probe": sha256_file(&bin.join("probe")).unwrap()});
    let time = Cell::new(merged_ms + 100);
    let clock_reads = Cell::new(0);
    let mut release = Release {
        repo: &repo,
        repository: "fixture/repo",
        computer: "node-a",
        revision: &merge,
        activation: "activation-1".into(),
        activated_at_ms: merged_ms + 1,
        binaries: binaries.as_object().unwrap(),
        bin,
        deadline: Instant::now() + TICK_BUDGET,
        clock: &|| {
            clock_reads.set(clock_reads.get() + 1);
            time.get()
        },
    };
    let item = Item {
        key: KEY,
        kind: "lane",
        done: "Live: Release reports ready.",
        evidence_kinds: &[],
    };
    let changed = Item {
        done: "Live: Some other point.",
        ..item
    };
    assert!(release
        .run_due(&state, Some(&changed))
        .unwrap_err()
        .contains("point is absent"));
    assert_eq!(release.run_due(&state, Some(&item)).unwrap(), 1);
    let initial = chain_record::read::<Install>(&state, writer)
        .unwrap()
        .unwrap();
    assert_eq!(
        initial.detail.entries[0].answers["Release reports ready"],
        GoalAnswer::Passed
    );
    assert_eq!(initial.detail.entries[0].watch_end_ms(), None);
    if failed {
        fs::write(&answer, "failed\n").unwrap();
    }
    time.set(time.get() + 7_200_000);
    let held = Writer::lock(&state, writer).unwrap();
    clock_reads.set(0);
    let _ = release.run_due(&state, Some(&item));
    assert_eq!(
        clock_reads.get(),
        0,
        "the final probe ran while a writer held the lock"
    );
    drop(held);
    assert_eq!(release.run_due(&state, None).unwrap(), 1);
    let watched = chain_record::read::<Install>(&state, writer)
        .unwrap()
        .unwrap();
    assert_eq!(watched.common.attempt, 2);
    assert_eq!(
        watched.detail.entries[0].watch_end_ms(),
        (!failed).then(|| time.get())
    );
    if many {
        for number in 2..=90 {
            release.activation = format!("activation-{number}");
            release.activated_at_ms = time.get() + 1;
            time.set(time.get() + 100);
            assert_eq!(release.run_due(&state, Some(&item)).unwrap(), 1);
        }
        let latest = chain_record::read::<Install>(&state, writer)
            .unwrap()
            .unwrap();
        assert_eq!(latest.detail.entries.len(), 2);
        assert!(latest
            .detail
            .entries
            .iter()
            .any(|entry| entry.activation == "activation-1" && entry.watch_end_ms().is_some()));
        assert!(latest
            .detail
            .entries
            .iter()
            .any(|entry| entry.activation == "activation-90"));
        time.set(time.get() + 7_200_000);
        assert_eq!(release.run_due(&state, Some(&item)).unwrap(), 1);
        release.activation = "activation-91".into();
        release.activated_at_ms = time.get() + 1;
        time.set(time.get() + 100);
        assert_eq!(release.run_due(&state, Some(&item)).unwrap(), 1);
        let latest = chain_record::read::<Install>(&state, writer)
            .unwrap()
            .unwrap();
        assert_eq!(latest.detail.entries.len(), 2);
        assert!(latest
            .detail
            .entries
            .iter()
            .any(|entry| entry.activation == "activation-90" && entry.watch_end_ms().is_some()));
        return;
    }
    if let Some(older) = older {
        let mut earlier = landing.clone();
        earlier.common.writer_run_id = "run-earlier".into();
        earlier.common.batch_id = "run-earlier".into();
        earlier.common.items[0].revision = older.clone();
        let earlier_time = "2026-12-26T15:00:00Z";
        earlier.common.time = earlier_time.parse().unwrap();
        earlier.detail.landing.merge_time = Some(earlier_time.parse().unwrap());
        earlier.detail.landing.merge_commit = Some(older);
        earlier.detail.landing.number = 2;
        fs::create_dir_all(state.join("runs/run-earlier")).unwrap();
        chain_record::write(&state, &earlier).unwrap();
        assert_eq!(release.run_due(&state, Some(&item)).unwrap(), 0);
        let extended = chain_record::read::<Install>(&state, writer)
            .unwrap()
            .unwrap();
        assert_eq!(extended.detail.entries[0].watch_end_ms(), None);
        assert_eq!(
            extended.detail.entries[0].watch_start_ms(),
            initial.detail.entries[0].watch_start_ms()
        );
        time.set(time.get() + 79_200_000);
        assert_eq!(release.run_due(&state, Some(&item)).unwrap(), 1);
        let final_watch = chain_record::read::<Install>(&state, writer)
            .unwrap()
            .unwrap();
        assert_eq!(
            final_watch.detail.entries[0].watch_end_ms(),
            Some(time.get())
        );
        assert_eq!(release.run_due(&state, Some(&item)).unwrap(), 0);
        return;
    }
    assert_eq!(
        watched.detail.entries[0].answers["Release reports ready"],
        if failed {
            GoalAnswer::Failed
        } else {
            GoalAnswer::Passed
        }
    );
    assert_eq!(release.run_due(&state, None).unwrap(), 0);
    let item = Item {
        key: KEY,
        kind: "lane",
        done: "Live: Release reports ready.",
        evidence_kinds: &[],
    };
    let plan = Acceptance::parse("LAMPS", declarations.as_bytes()).unwrap();
    let facts = || Proofs {
        merged: true,
        ci_run: Some(1),
        reviewed: true,
        live: vec![LiveEvidence {
            receipt_computer: release.computer.into(),
            receipt_activation: release.activation.clone(),
            receipt_revision: merge.clone(),
            merge_commit: merge.clone(),
            merged_at_ms: merged_ms,
            observed_at_ms: time.get(),
            watch_secs: 7200,
            incident_during_watch: false,
            install: watched.detail.entries[0].clone(),
        }],
        ..Proofs::default()
    };
    assert_eq!(facts().decide(&item, Some(&plan)).is_err(), failed);
    crate::keeper_policy::refresh_preview::fixture_watch_write(
        (module_path!(), test),
        declarations.as_bytes(),
        facts,
        &state,
        landing.clone(),
        watched.clone(),
    );
    fs::write(
        repo.join("acceptance.d/LAMPS.toml"),
        format!(
            r#"{declarations}
[[checks]]
point = "The test passes"
test = {{ file = "tests/sample.rs", name = "absent" }}
"#
        ),
    )
    .unwrap();
    let invalid = commit("declaration names a missing test");
    let release = Release {
        revision: &invalid,
        ..release
    };
    let error = release
        .run_one(
            &state,
            WatchLanding::read(&landing).unwrap(),
            KEY,
            7200,
            None,
        )
        .unwrap_err();
    assert!(
        error.contains("test absent in tests/sample.rs is missing"),
        "{error}"
    );
}

/// The direct command loader refuses an interpreter script, even if it is indexed in a receipt.
#[test]
fn an_installed_script_is_not_a_native_probe() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("script");
    fs::write(&path, b"#!/bin/sh\nexit 0\n").unwrap();
    assert!(!native_binary(&path));
}

/// Run two real due ticks on a fixture host and return its verified binary digests.
pub(crate) fn fixture_watch_on_host(
    repo: &Path,
    host_state: &Path,
    computer: &str,
    revision: &str,
    activated_at_ms: u64,
    activation: String,
) -> Value {
    let bin = tempfile::tempdir().unwrap();
    executable_test_support::write_ready_executable(
        bin.path().join("probe"),
        fs::read("/usr/bin/true").unwrap(),
    );
    let binaries = json!({"probe": sha256_file(&bin.path().join("probe")).unwrap()});
    let time = Cell::new(activated_at_ms + 10);
    let release = Release {
        repo,
        repository: "fixture/repo",
        computer,
        revision,
        activation,
        activated_at_ms,
        binaries: binaries.as_object().unwrap(),
        bin: bin.path().to_owned(),
        deadline: Instant::now() + TICK_BUDGET,
        clock: &|| time.get(),
    };
    assert_eq!(release.run_due(host_state, None).unwrap(), 1);
    time.set(time.get() + 7_200_000);
    assert_eq!(release.run_due(host_state, None).unwrap(), 1);
    binaries
}
