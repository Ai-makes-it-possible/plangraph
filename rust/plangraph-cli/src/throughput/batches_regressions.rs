use super::*;
use pg_worker_core::git_test_support::{command, main_checkout};

/// Read the fixture repository's current full object ID.
fn revision(root: &Path) -> String {
    let out = command(root).args(["rev-parse", "HEAD"]).output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().into()
}

/// Advance the synthetic repository by one real commit.
fn commit(root: &Path, title: &str) -> String {
    assert!(command(root)
        .args(["commit", "--allow-empty", "-qm", title])
        .status()
        .unwrap()
        .success());
    revision(root)
}

/// Cover exact, descendant, older and incomparable revisions using literal Git ancestry.
#[test]
fn install_requires_ancestry_and_trusted_acceptance() {
    let root = main_checkout();
    let older = revision(root.path());
    let merged = commit(root.path(), "fixture merge");
    let descendant = commit(root.path(), "fixture descendant");
    assert!(command(root.path())
        .args(["checkout", "-q", "--detach", &older])
        .status()
        .unwrap()
        .success());
    let unrelated = commit(root.path(), "fixture side");
    local_run(root.path(), RUN);
    merge(root.path(), 1, HEAD, &merged);
    for (index, (revision, activation, digest, answers, accepted)) in [
        (
            descendant.as_str(),
            "activation",
            "digest",
            json!({"goal":"passed"}),
            true,
        ),
        (
            older.as_str(),
            "activation",
            "digest",
            json!({"goal":"passed"}),
            false,
        ),
        (
            unrelated.as_str(),
            "activation",
            "digest",
            json!({"goal":"passed"}),
            false,
        ),
        (merged.as_str(), "", "", json!({}), false),
        (
            merged.as_str(),
            "unverified",
            "digest",
            json!({"goal":"passed"}),
            false,
        ),
        (
            merged.as_str(),
            "activation",
            "digest",
            json!({"other":"passed"}),
            false,
        ),
        (
            merged.as_str(),
            "activation",
            "digest",
            json!({"goal":"failed"}),
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        save::<Install>(
            root.path(),
            install_receipt(index as u64 + 1, revision, activation, digest, answers),
        );
        assert_eq!(
            matches!(selected(root.path()).install, Fact::Recorded(_)),
            accepted,
            "{revision}/{activation}"
        );
    }
}

/// An imported revision mismatch cannot stand in for an admitted item revision.
#[test]
fn stale_queue_falls_back_but_wrong_roster_cannot_prove_a_merge() {
    let root = tempfile::tempdir().unwrap();
    local_run(root.path(), RUN);
    merge(root.path(), 1, HEAD, MERGE);
    let chain = root.path().join("runs").join(RUN).join("chain");
    let mut write = read::<Write>(root.path(), RUN, None, &Default::default());
    let Fact::Recorded(ref mut write) = write else {
        panic!("expected write")
    };
    write.common.attempt = 2;
    write.detail.head = NEXT_HEAD.into();
    chain_record::write(root.path(), write).unwrap();
    let mut writer = receipt(RUN, "merged", 1, landing(NEXT_HEAD, NEXT_MERGE));
    fs::write(chain.join(Landing::FILE), writer.to_string()).unwrap();
    assert!(
        matches!(selected(root.path()).land, Fact::Recorded(row) if row.detail.merge_commit.as_deref() == Some(NEXT_MERGE))
    );

    let mut close = receipt(
        RUN,
        "done",
        1,
        json!({
            "missing_goals":[],
            "proofs":{"goal":{"line":"Passed","reference":format!("https://github.com/{REPO}/commit/{NEXT_MERGE}")}}
        }),
    );
    close["items"][0]["revision"] = json!("different");
    save::<Outcome>(root.path(), close);
    assert!(matches!(selected(root.path()).close, Fact::Unreadable));

    writer["items"][0]["revision"] = json!("different");
    fs::write(chain.join(LandingQueue::FILE), writer.to_string()).unwrap();
    fs::remove_file(chain.join(Landing::FILE)).unwrap();
    assert!(!matches!(selected(root.path()).land, Fact::Recorded(_)));
}

/// Changes between bracket reads discard the dependent sample and retry once.
#[test]
fn receipt_sample_retries_and_reports_repeated_changes() {
    use std::cell::Cell;
    let current = Cell::new(1);
    let reads = Cell::new(0);
    let sample = || {
        reads.set(reads.get() + 1);
        current.replace(2)
    };
    assert_eq!(consistent(|| current.get(), sample), (2, 2, true));
    assert_eq!(reads.get(), 2);
    let sample = || current.replace(current.get() + 1);
    assert_eq!(consistent(|| current.get(), sample), (3, 3, false));
}
