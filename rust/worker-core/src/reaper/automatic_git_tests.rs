//! Local Git evidence exercised through the hand-writer cleanup pass.
use super::*;

/// One ineligible clone must not fail the scheduled pass for its siblings.
#[test]
fn hand_writer_reaper_keeps_clone_local_ineligibility_nonfatal() {
    let fixture = Fixture::new();
    let no_origin = fixture.clone("no-origin");
    git(&no_origin, &["remote", "remove", "origin"]);
    let local_origin = fixture.clone("local-origin");
    let relative_origin = fixture.clone("relative-origin");
    git(
        &relative_origin,
        &["remote", "set-url", "origin", "../../seed"],
    );
    let unborn = fixture.roots[0].join("unborn");
    fs::create_dir(&unborn).unwrap();
    git(&unborn, &["init", "-b", "topic-unborn"]);
    let cleanup =
        fixture.cleanup(&|_, _| panic!("ineligible clones must skip before process checks"));
    let mut report = Report::default();
    fixture.inspect(
        &cleanup,
        Mode::ClonesAndTargets,
        &crate::sweep_facts::origin_branch_pulls,
        &mut report,
    );
    assert!(report.error.is_none(), "{report:?}");
    for (path, reason) in [
        (no_origin, "no origin remote"),
        (local_origin, "origin has no hosted pull requests"),
        (relative_origin, "origin has no hosted pull requests"),
        (unborn, "unborn HEAD"),
    ] {
        assert!(path.exists(), "{report:?}");
        kept(&report, &path, reason);
    }
}

/// Local-only history in any ref namespace or only in the reflog keeps the clone.
#[test]
fn hand_writer_reaper_keeps_unpublished_refs_and_reflogs() {
    for (name, reference) in [
        ("notes", Some("refs/notes/commits")),
        ("replace", Some("refs/replace")),
        ("custom", Some("refs/custom/local")),
        ("tracking", Some("refs/remotes/origin/local")),
        ("reflog", None),
    ] {
        let fixture = Fixture::new();
        let clone = fixture.clone(name);
        let branch = format!("topic-{name}");
        git(&clone, &["switch", "--detach"]);
        git(&clone, &["commit", "--allow-empty", "-m", "local work"]);
        if let Some(reference) = reference {
            if name == "replace" {
                git(&clone, &["replace", &branch, "HEAD"]);
            } else {
                git(&clone, &["update-ref", reference, "HEAD"]);
            }
        }
        git(&clone, &["switch", &branch]);
        if reference.is_some() {
            git(&clone, &["reflog", "expire", "--expire=all", "--all"]);
        }
        let report = fixture.reap(Mode::ClonesAndTargets, None);
        assert!(report.error.is_none(), "{name}: {report:?}");
        assert!(clone.exists(), "{name}: {report:?}");
        kept(&report, &clone, "unpushed commits");
    }
}

/// A candidate tree that vanishes during inspection is a nonfatal skip.
#[test]
fn hand_writer_reaper_skips_a_vanished_tree() {
    let fixture = Fixture::new();
    let cleanup = fixture.cleanup(&|_, _| Ok(false));
    let missing = fixture.roots[0].join("vanished");
    let policy = crate::cleanup_policy::Policy::load_required(&fixture.config).unwrap();
    let error = cleanup.walk(&missing, None, &policy, false).unwrap_err();
    let mut report = Report::default();
    keep(&mut report, &missing, error);
    assert!(report.error.is_none(), "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
}
