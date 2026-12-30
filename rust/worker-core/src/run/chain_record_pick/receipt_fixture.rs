//! Synthetic inputs for the checked handover that must precede Pick publication.

use super::{content_digest, Item, Pick, Sealed, Spec};
use crate::run::{
    chain_record::{self, Admission, Common, Receipt, Step},
    lifecycle,
};
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use std::{fs, io, path::Path};

const RUN: &str = "run-pickfixture";
const OTHER_RUN: &str = "run-otherfixture";
const BATCH: &str = "pick-fixture";
const REPO: &str = "fixture/repo";
const KEY: &str = "fixture:ONE";
const SECOND: &str = "fixture:TWO";
const SELECTED: &str = "2026-01-01T00:00:00Z";
const SELECTED_SECOND: &str = "2025-12-31T23:59:00Z";
const GRANTED: &str = "2026-01-01T00:02:00Z";
const GRANTED_SECOND: &str = "2026-01-01T00:02:01Z";
const APPROVER: &str = "fixture-approver";

/// Use deterministic times so a recovered write can replay the same receipt.
fn at(timestamp: &str) -> DateTime<Utc> {
    timestamp.parse().unwrap()
}

/// Seal a complete ordered selection with preclaim revisions and artifact pins.
fn selection() -> Sealed {
    let observed = at(SELECTED);
    Sealed::new(
        observed,
        Ok(Pick {
            id: BATCH.into(),
            items: [(KEY, 4, SELECTED), (SECOND, 9, SELECTED_SECOND)]
                .into_iter()
                .map(|(key, epoch, revision)| Item {
                    key: key.into(),
                    epoch,
                    revision: revision.into(),
                })
                .collect(),
            spec: Spec {
                path: "docs/specs/fixture.md".into(),
                digest: content_digest(json!("fixture spec")),
                commit: "a".repeat(40),
            },
            made: observed.timestamp(),
            valid_until: observed.timestamp() + 3600,
            wish: "fixture:WISH".into(),
            card: json!({
                "batch_id": BATCH,
                "item_keys": [KEY, SECOND],
                "batch_steps": {"batch_key": BATCH, "repo": REPO, "base": "a".repeat(40)},
                "push_ref": "refs/heads/lane/fixture",
                "run_kind": "native-codex",
            }),
            brief: "Synthetic writer brief.".into(),
        }),
    )
}

/// Model the persisted fields of a complete run-bound admission after the claim.
fn admission() -> Receipt<Admission> {
    Receipt {
        common: Common {
            schema: chain_record::SCHEMA,
            batch_id: BATCH.into(),
            writer_run_id: RUN.into(),
            repository: REPO.into(),
            items: [(KEY, GRANTED), (SECOND, GRANTED_SECOND)]
                .into_iter()
                .map(|(key, revision)| chain_record::Item {
                    key: key.into(),
                    revision: revision.into(),
                })
                .collect(),
            time: at(GRANTED_SECOND),
            attempt: 1,
            state: "admitted".into(),
            reason: None,
        },
        detail: Admission {
            claimant: "fixture-claimant".into(),
            epochs: [(KEY.into(), 5), (SECOND.into(), 10)].into(),
            launch_claimed: Some([KEY.into(), SECOND.into()].into()),
            run_bound: true,
            implicit_launch: None,
            computer: "fixture-worker".into(),
            branch: "refs/heads/lane/fixture".into(),
            base_commit: "a".repeat(40),
            reserved_head: None,
        },
    }
}

/// Supply the expected wire content from explicit fixtures for both sides of the boundary.
fn expected_receipt(pick: &Pick, admitted: &Common) -> Receipt<chain_record::Pick> {
    Receipt {
        common: Common {
            state: "picked".into(),
            ..admitted.clone()
        },
        detail: chain_record::Pick {
            wish: json!(pick.wish),
            card_digest: content_digest(pick.card.clone()),
            brief_digest: content_digest(json!(pick.brief)),
            created: DateTime::from_timestamp(pick.made, 0).unwrap(),
            expires: DateTime::from_timestamp(pick.valid_until, 0).unwrap(),
            start_given_by: APPROVER.into(),
        },
    }
}

/// Read the same typed receipt files the downstream readers use.
#[test]
fn fixture_receipt_uses_granted_revisions_and_preserves_the_seal() {
    let state = tempfile::tempdir().unwrap();
    let seal = selection();
    let original = serde_json::to_vec(&seal).unwrap();
    let verified = seal.open().unwrap();
    let picked = verified.pick.as_ref().unwrap();
    let admission = admission();
    chain_record::write(state.path(), &admission).unwrap();
    let expected = expected_receipt(picked, &admission.common);
    chain_record::write(state.path(), &expected).unwrap();
    let saved = chain_record::read::<chain_record::Pick>(state.path(), RUN)
        .unwrap()
        .unwrap();
    let granted = chain_record::read::<Admission>(state.path(), RUN)
        .unwrap()
        .unwrap();
    assert_eq!(saved, expected);
    assert_eq!(saved.common.writer_run_id, granted.common.writer_run_id);
    assert_eq!(saved.common.batch_id, granted.common.batch_id);
    assert_eq!(saved.common.repository, granted.common.repository);
    assert_eq!(saved.common.items, granted.common.items);
    for (selected, admitted) in picked.items.iter().zip(&saved.common.items) {
        assert_eq!(selected.key, admitted.key);
        assert_ne!(selected.revision, admitted.revision);
    }
    assert_eq!(serde_json::to_vec(&verified).unwrap(), original);
}

/// Isolate the missing proof even when seals, epochs and admitted revisions have valid shapes.
#[test]
fn fixture_admission_cannot_distinguish_two_preclaim_revisions_or_supply_approval() {
    let seal = selection().open().unwrap();
    let mut tampered = selection();
    let changed_revision = "2026-01-01T00:01:00Z";
    tampered.pick.as_mut().unwrap().items[0].revision = changed_revision.into();
    assert_eq!(tampered.open().unwrap_err(), "pick_digest_changed");
    let mut changed = selection().pick.unwrap();
    changed.items[0].revision = changed_revision.into();
    let changed = Sealed::new(at(SELECTED), Ok(changed)).open().unwrap();
    let admitted = admission();
    let first = expected_receipt(seal.pick.as_ref().unwrap(), &admitted.common);
    let second = expected_receipt(changed.pick.as_ref().unwrap(), &admitted.common);
    assert_ne!(seal.digest, changed.digest);
    assert_eq!(first, second);

    let mut no_approval = serde_json::to_value(first).unwrap();
    no_approval
        .as_object_mut()
        .unwrap()
        .remove("start_given_by");
    let state = tempfile::tempdir().unwrap();
    chain_record::write(state.path(), &admitted).unwrap();
    fs::write(
        chain_dir(state.path(), RUN).join(chain_record::Pick::FILE),
        serde_json::to_vec(&no_approval).unwrap(),
    )
    .unwrap();
    let error = chain_record::read::<chain_record::Pick>(state.path(), RUN).unwrap_err();
    assert!(error.to_string().contains("missing field `start_given_by`"));
    let saved = chain_record::read::<Admission>(state.path(), RUN)
        .unwrap()
        .unwrap();
    let admission_fields = serde_json::to_value(saved).unwrap();
    assert!(admission_fields.get("start_given_by").is_none());
    assert!(admission_fields.get("digest").is_none());
}

/// Resolve the actual receipt directory for local fixture faults.
fn chain_dir(state: &Path, run: &str) -> std::path::PathBuf {
    crate::run::record::run_dir(state, run)
        .unwrap()
        .join("chain")
}

/// Reject a copied run header, a conflicting attempt, and changed roster identity on disk.
#[test]
fn fixture_receipt_refuses_wrong_run_and_conflicting_publication() {
    let state = tempfile::tempdir().unwrap();
    let seal = selection().open().unwrap();
    let admitted = admission();
    let expected = expected_receipt(seal.pick.as_ref().unwrap(), &admitted.common);
    chain_record::write(state.path(), &admitted).unwrap();
    chain_record::write(state.path(), &expected).unwrap();

    let other = chain_dir(state.path(), OTHER_RUN);
    fs::create_dir_all(&other).unwrap();
    assert_eq!(
        chain_record::read::<Admission>(state.path(), OTHER_RUN).unwrap(),
        None
    );
    let original = chain_dir(state.path(), RUN);
    for file in [Admission::FILE, chain_record::Pick::FILE] {
        let bytes = fs::read(original.join(file)).unwrap();
        fs::write(other.join(file), bytes).unwrap();
    }
    let error = chain_record::read::<Admission>(state.path(), OTHER_RUN).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    let error = chain_record::read::<chain_record::Pick>(state.path(), OTHER_RUN).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);

    let mut conflict = expected.clone();
    conflict.detail.brief_digest = content_digest(json!("changed brief"));
    assert_eq!(
        chain_record::write(state.path(), &conflict)
            .unwrap_err()
            .to_string(),
        "chain receipt needs the next attempt",
    );
    for items in [
        expected.common.items.iter().rev().cloned().collect(),
        vec![expected.common.items[0].clone()],
        vec![
            chain_record::Item {
                key: KEY.into(),
                revision: SELECTED.into(),
            },
            expected.common.items[1].clone(),
        ],
    ] {
        let mut conflict = expected.clone();
        conflict.common.attempt = 2;
        conflict.common.items = items;
        assert_eq!(
            chain_record::write(state.path(), &conflict)
                .unwrap_err()
                .to_string(),
            "chain receipt identity changed",
        );
    }
    assert_eq!(
        chain_record::read::<chain_record::Pick>(state.path(), RUN).unwrap(),
        Some(expected)
    );
}

/// Interrupt the existing writer after rename and retry its pending notification exactly once.
#[test]
fn fixture_receipt_exact_replay_recovers_pending_notification_without_release() {
    let state = tempfile::tempdir().unwrap();
    let root = state.path();
    let run_dir = crate::run::record::run_dir(root, RUN).unwrap();
    let record = run_dir.join("record.json");
    let registration = json!({"run_id": RUN, "status": "running", "host": "local"});
    lifecycle::publish(root, &record, &registration).unwrap();
    let admitted = admission();
    chain_record::write(root, &admitted).unwrap();
    let sealed_bytes = serde_json::to_vec(&selection()).unwrap();
    let seal: Sealed = serde_json::from_slice(&sealed_bytes).unwrap();
    let seal = seal.open().unwrap();
    let expected = expected_receipt(seal.pick.as_ref().unwrap(), &admitted.common);
    let published = root.join("run-lifecycle/published");
    let watermark = fs::read(&published).unwrap();
    fs::write(&published, b"unreadable").unwrap();

    assert!(chain_record::write(root, &expected).is_err());
    let chain = chain_dir(root, RUN);
    let pending = chain.join(format!("{}.notify-pending", chain_record::Pick::FILE));
    let receipt_path = chain.join(chain_record::Pick::FILE);
    let before = fs::read(&receipt_path).unwrap();
    assert!(pending.exists());
    assert_eq!(
        chain_record::read::<chain_record::Pick>(root, RUN).unwrap(),
        Some(expected.clone())
    );

    fs::write(&published, &watermark).unwrap();
    let mut regenerated = expected.clone();
    regenerated.common.time += TimeDelta::seconds(1);
    assert!(chain_record::write(root, &regenerated).is_err());
    assert!(pending.exists());
    let seal: Sealed = serde_json::from_slice(&sealed_bytes).unwrap();
    let admitted = chain_record::read::<Admission>(root, RUN).unwrap().unwrap();
    let replay = expected_receipt(&seal.open().unwrap().pick.unwrap(), &admitted.common);
    assert_eq!(replay, expected);
    chain_record::write(root, &replay).unwrap();
    assert!(!pending.exists());
    let after = fs::read(&published).unwrap();
    assert_ne!(after, watermark);
    chain_record::write(root, &replay).unwrap();
    assert_eq!(fs::read(&published).unwrap(), after);
    assert_eq!(fs::read(receipt_path).unwrap(), before);
    assert!(!run_dir.join("batch-handoff.json").exists());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(record).unwrap()).unwrap(),
        registration,
    );
}
