//! Protection policy and bounded probe fixtures for automatic cleanup.
use super::*;

/// A source cleanup must still be authorized after its last process inspection.
#[test]
fn hand_writer_rechecks_publication_and_pr_at_unlink() {
    for (name, reason) in [
        ("reopened", "open PR"),
        ("remote-ref", "unpushed commits"),
        ("local-tag", "unpushed commits"),
    ] {
        let fixture = Fixture::new();
        let clone = fixture.clone(name);
        let probes = std::cell::Cell::new(0);
        let cleanup = Cleanup {
            state: &fixture.state,
            guards: Guards::default(),
            units: vec![],
            end: Instant::now() + Duration::from_secs(30),
            in_use: &|path, _| {
                assert_eq!(path, clone);
                probes.set(probes.get() + 1);
                if probes.get() == 2 {
                    if name == "remote-ref" {
                        git(path, &["push", "origin", "--delete", "topic-remote-ref"]);
                    } else if name == "local-tag" {
                        git(path, &["switch", "--detach"]);
                        git(path, &["commit", "--allow-empty", "-m", "local commit"]);
                        git(path, &["tag", "local-only"]);
                        git(path, &["switch", "topic-local-tag"]);
                    }
                }
                Ok(false)
            },
        };
        let mut report = Report::default();
        cleanup.hand_writers(
            &fixture.roots,
            Mode::ClonesAndTargets,
            &|_, _| {
                let mut rows = closed();
                if name == "reopened" && probes.get() >= 2 {
                    rows[0].state = "OPEN".into();
                }
                Ok(rows)
            },
            &mut report,
        );
        assert_eq!(probes.get(), 2);
        assert!(clone.exists(), "{name}: {report:?}");
        kept(&report, &clone, reason);
    }
}

/// Exact project names protect directories without mistaking an artifact for a project.
#[test]
fn hand_writer_keeps_configured_projects_nested_under_a_candidate() {
    const CHILD: &str = "PG_TEST_HAND_WRITER_PROTECTED_DESCENDANTS";
    if env::var_os(CHILD).is_none() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("plangraph");
        fs::create_dir(&config).unwrap();
        fs::write(
            config.join("protected-projects.json"),
            b"[\"fixture-project\"]",
        )
        .unwrap();
        let output = std::process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "automatic_reap::tests::authority_cases::hand_writer_keeps_configured_projects_nested_under_a_candidate", "--nocapture"])
            .env(CHILD, "1").env("XDG_CONFIG_HOME", temp.path()).output().unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    }
    let fixture = Fixture::new();
    let source = fixture.clone("one");
    let cached = fixture.clone("two");
    let artifacts = fixture.clone("three");
    let nested = source.join("nested/fixture-project");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("data"), "keep").unwrap();
    git(&source, &["add", "."]);
    git(&source, &["commit", "-m", "keep nested project"]);
    git(&source, &["push", "origin", "HEAD"]);
    let target = cache(&cached);
    fs::create_dir(target.join("fixture-project")).unwrap();
    let artifact_target = cache(&artifacts);
    fs::write(artifact_target.join("fixture-project"), "compiled binary").unwrap();
    let report = fixture.reap(Mode::ClonesAndTargets, None);
    for path in [&source, &target] {
        assert!(path.exists(), "{report:?}");
        kept(&report, path, "protected project");
    }
    assert!(!artifact_target.exists(), "{report:?}");
}

/// Expected root refusals keep the path without raising a safety-authority alert.
#[test]
fn hand_writer_expected_root_skips_are_nonfatal() {
    let fixture = Fixture::new();
    let missing = fixture.tmp.path().join("missing");
    let protected = fixture.tmp.path().join("basic-analysis");
    fs::create_dir(&protected).unwrap();
    let cleanup = Cleanup {
        state: &fixture.state,
        guards: Guards::default(),
        units: vec![],
        end: Instant::now() + Duration::from_secs(30),
        in_use: &|_, _| panic!("must skip before probing processes"),
    };
    let mut report = Report::default();
    cleanup.hand_writers(
        &[missing.clone(), protected.clone()],
        Mode::ClonesAndTargets,
        &|_, _| panic!("must skip before probing PRs"),
        &mut report,
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|row| row.starts_with(&format!("{}: ", missing.display()))),
        "{report:?}"
    );
    kept(&report, &protected, "protected project");
    let expired = Cleanup {
        end: Instant::now(),
        ..cleanup
    };
    expired.hand_writers(
        &fixture.roots,
        Mode::ClonesAndTargets,
        &|_, _| panic!("must skip before probing PRs"),
        &mut report,
    );
    kept(&report, &fixture.roots[0], "cleanup budget exhausted");
    assert!(report.error.is_none(), "{report:?}");
}

/// A reopened pull at the final process check also vetoes cache-only reclamation.
#[test]
fn hand_writer_targets_only_checks_pr_at_unlink() {
    let fixture = Fixture::new();
    let clone = fixture.clone("one");
    let target = cache(&clone);
    let reopened = std::cell::Cell::new(false);
    let cleanup = Cleanup {
        state: &fixture.state,
        guards: Guards::default(),
        units: vec![],
        end: Instant::now() + Duration::from_secs(30),
        in_use: &|path, _| {
            assert_eq!(path, target);
            reopened.set(true);
            Ok(false)
        },
    };
    let mut report = Report::default();
    cleanup.hand_writers(
        &fixture.roots,
        Mode::TargetsOnly,
        &|_, _| {
            let mut rows = closed();
            if reopened.get() {
                rows[0].state = "OPEN".into();
            }
            Ok(rows)
        },
        &mut report,
    );
    assert!(target.exists(), "{report:?}");
    kept(&report, &target, "open PR");
}

/// An empty checkout must not take a PR query from a cache-bearing checkout.
#[test]
fn hand_writer_targets_only_probes_once_and_skips_targetless_clones() {
    let fixture = Fixture::new();
    let empty = fixture.clone("one");
    let cached = fixture.clone("two");
    let target = cache(&cached);
    let calls = std::cell::RefCell::new(Vec::new());
    let cleanup = Cleanup {
        state: &fixture.state,
        guards: Guards::default(),
        units: vec![],
        end: Instant::now() + Duration::from_secs(30),
        in_use: &|_, _| Ok(false),
    };
    let mut report = Report::default();
    cleanup.hand_writers(
        &fixture.roots,
        Mode::TargetsOnly,
        &|path, _| {
            calls.borrow_mut().push(path.to_path_buf());
            Ok(closed())
        },
        &mut report,
    );
    assert_eq!(calls.borrow().as_slice(), std::slice::from_ref(&cached));
    assert!(
        empty.exists() && cached.exists() && !target.exists(),
        "{report:?}"
    );
}
