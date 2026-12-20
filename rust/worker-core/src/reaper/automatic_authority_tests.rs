//! Protection policy and bounded probe fixtures for automatic cleanup.
use super::*;

/// The configured project name protects nested source as well as nested cache files.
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
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    }
    let fixture = Fixture::new();
    let source = fixture.clone("one");
    let cached = fixture.clone("two");
    let nested = source.join("nested/fixture-project");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("data"), "keep").unwrap();
    git(&source, &["add", "."]);
    git(&source, &["commit", "-m", "keep nested project"]);
    git(&source, &["push", "origin", "HEAD"]);
    let target = cache(&cached);
    fs::create_dir(target.join("fixture-project")).unwrap();
    let report = fixture.reap(Mode::ClonesAndTargets, None);
    for path in [&source, &target] {
        assert!(path.exists(), "{report:?}");
        kept(&report, path, "protected project");
    }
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
