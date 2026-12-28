//! Temporary Git remotes exercise the same cleanup path as the sweep service.
use super::*;
use crate::{git_test_support, shared_target::CACHEDIR_SIGNATURE, sweep_facts::Pull};
#[path = "automatic_git_tests.rs"]
mod git_cases;
#[path = "hand_writer_idle_tests.rs"]
mod idle_cases;

struct Fixture {
    tmp: tempfile::TempDir,
    roots: Vec<PathBuf>,
    state: PathBuf,
    seed: PathBuf,
    config: PathBuf,
}

/// Run Git against the temporary repositories without using the host's Git configuration.
fn git(repo: &Path, args: &[&str]) {
    let output = git_test_support::command(repo).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {:?}", output.stderr);
}

impl Fixture {
    /// Seed a local origin, a hand-writer root and an empty cleanup state.
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("writers");
        let state = tmp.path().join("state");
        let seed = tmp.path().join("seed");
        for directory in [&root, &state, &seed] {
            fs::create_dir(directory).unwrap();
        }
        git(&seed, &["init", "-b", "main"]);
        fs::write(seed.join(".gitignore"), "target/\n").unwrap();
        fs::write(seed.join("source"), "original\n").unwrap();
        git(&seed, &["add", "."]);
        git(&seed, &["commit", "-m", "base"]);
        let config = state.join("protected-projects.json");
        fs::write(&config, "[]").unwrap();
        Self {
            tmp,
            config,
            roots: vec![root],
            state,
            seed,
        }
    }

    /// Publish a distinct branch while tracking only main to isolate local ref fixtures.
    fn clone(&self, name: &str) -> PathBuf {
        let branch = format!("topic-{name}");
        let checkout = self.roots[0].join(name);
        git(
            &self.seed,
            &[
                "clone",
                "--single-branch",
                self.seed.to_str().unwrap(),
                checkout.to_str().unwrap(),
            ],
        );
        git(&checkout, &["switch", "-c", &branch]);
        fs::write(checkout.join("source"), format!("{name}\n")).unwrap();
        git(&checkout, &["commit", "-am", "publish branch"]);
        git(&checkout, &["push", "origin", "HEAD"]);
        checkout
    }

    /// Seed idle and unpinned cleanup evidence for a fixture.
    fn cleanup<'a>(
        &'a self,
        in_use: &'a dyn Fn(&Path, Instant) -> io::Result<bool>,
    ) -> Cleanup<'a> {
        Cleanup {
            state: &self.state,
            guards: Guards::default(),
            units: vec![],
            refresh_guards: None,
            end: Instant::now() + Duration::from_secs(30),
            cargo_inventory: None,
            in_use,
        }
    }

    /// Inspect using this fixture's explicit project policy.
    fn inspect(
        &self,
        cleanup: &Cleanup<'_>,
        mode: Mode,
        pulls: &PullReader<'_>,
        report: &mut Report,
    ) {
        hand_writer::Pass {
            cleanup,
            pulls,
            config: Some(&self.config),
            apply: true,
            allow_local_origins: true,
            now: aged(),
        }
        .inspect(&self.roots, mode, report);
    }

    /// Drive the scheduled pass with local authority fixtures and actual Git commands.
    fn reap(&self, mode: Mode, busy: Option<&Path>) -> Report {
        let in_use = |path: &Path, _| Ok(busy.is_some_and(|reference| reference.starts_with(path)));
        let cleanup = self.cleanup(&in_use);
        let mut report = Report::default();
        self.inspect(
            &cleanup,
            mode,
            &|_, branch, _| {
                let state = match branch {
                    "topic-open" => "OPEN",
                    "topic-merged" => "MERGED",
                    _ => "CLOSED",
                };
                let pull = |state: &str| Pull {
                    number: 1,
                    state: state.into(),
                    sha: "a".repeat(40),
                };
                Ok(if state == "OPEN" {
                    vec![pull("CLOSED"), pull("OPEN")]
                } else {
                    vec![pull(state)]
                })
            },
            &mut report,
        );
        report
    }
}

/// A time at which every fixture file is older than each age limit.
fn aged() -> std::time::SystemTime {
    std::time::SystemTime::now() + Duration::from_secs(72 * 3600)
}

/// Put Cargo's marker and a measurable artifact in an ignored target.
fn cache(checkout: &Path) -> PathBuf {
    let target = checkout.join("target");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("CACHEDIR.TAG"), CACHEDIR_SIGNATURE).unwrap();
    fs::write(target.join("artifact"), [0; 512]).unwrap();
    target
}

/// Completed branches may lose caches separately from their source trees.
#[test]
fn hand_writer_reaps_finished_clones_and_preserves_source_with_work() {
    let fixture = Fixture::new();
    let merged = fixture.clone("merged");
    let closed = fixture.clone("closed");
    let open = fixture.clone("open");
    let dirty = fixture.clone("dirty");
    let unpushed = fixture.clone("unpushed");
    let stale = fixture.clone("stale");
    let pull_only = fixture.clone("pull-only");
    let tracked = fixture.clone("tracked");
    let targets = [&merged, &open, &dirty, &unpushed, &tracked].map(|path| cache(path));
    fs::write(dirty.join("source"), "work in progress").unwrap();
    fs::write(unpushed.join("source"), "not published").unwrap();
    git(&unpushed, &["commit", "-am", "local"]);
    git(
        &stale,
        &["update-ref", "refs/remotes/origin/topic-stale", "HEAD"],
    );
    git(&fixture.seed, &["branch", "-D", "topic-stale"]);
    git(
        &fixture.seed,
        &[
            "update-ref",
            "refs/pull/1/head",
            "refs/heads/topic-pull-only",
        ],
    );
    git(&fixture.seed, &["branch", "-D", "topic-pull-only"]);
    git(&tracked, &["add", "-f", "target/artifact"]);
    git(&tracked, &["commit", "-m", "track data in target"]);
    git(&tracked, &["push", "origin", "HEAD"]);

    let report = fixture.reap(Mode::ClonesAndTargets, None);
    assert!(
        !merged.exists() && !closed.exists() && !pull_only.exists(),
        "{report:?}"
    );
    assert!(targets[4].exists(), "{report:?}");
    assert!(
        !targets[1].exists() && open.join("source").exists(),
        "{report:?}"
    );
    assert!(!targets[2].exists() && !targets[3].exists(), "{report:?}");
    assert!(
        dirty.exists() && unpushed.exists() && stale.exists(),
        "{report:?}"
    );
    assert!(report.freed_bytes >= 3 * 512, "{report:?}");
    kept(&report, &open, "open PR");
    kept(&report, &dirty, "dirty checkout");
    kept(&report, &unpushed, "unpushed commits");
    kept(&report, &stale, "unpushed commits");
    kept(
        &report,
        &targets[4],
        "target contains tracked or non-ignored files",
    );
}

/// Process references, protected descendants and symlink aliases preserve data.
#[test]
fn hand_writer_preserves_active_and_protected_paths() {
    let fixture = Fixture::new();
    let active = fixture.clone("active");
    let target = cache(&active);
    let protected = fixture.clone("protected");
    let subdir = protected.join("notes-basic-analysis-data");
    fs::create_dir(&subdir).unwrap();
    fs::write(subdir.join("data"), "keep").unwrap();
    git(&protected, &["add", "."]);
    git(&protected, &["commit", "-m", "add protected data"]);
    git(&protected, &["push", "origin", "HEAD"]);
    let external = fixture.tmp.path().join("outside");
    fs::create_dir(&external).unwrap();
    let alias = fixture.roots[0].join("alias");
    std::os::unix::fs::symlink(&external, &alias).unwrap();

    let report = fixture.reap(Mode::ClonesAndTargets, Some(&target.join("artifact")));
    assert!(report.actions.is_empty(), "{report:?}");
    assert!(target.exists() && subdir.exists() && external.exists());
    kept(&report, &target, "in use by a live process");
    kept(&report, &protected, "protected project");
    kept(&report, &alias, "not a plain directory");
}

/// Release admission may recover cache bytes while preserving the finished clone.
#[test]
fn hand_writer_targets_only_keeps_source() {
    let fixture = Fixture::new();
    let clone = fixture.clone("closed");
    let target = cache(&clone);
    let report = fixture.reap(Mode::TargetsOnly, None);
    assert!(
        !target.exists() && clone.join("source").exists(),
        "{report:?}"
    );
    assert_eq!(report.actions.len(), 1, "{report:?}");
}

/// Report-only mode projects eligible caches and clones without a removal receipt.
#[test]
fn hand_writer_report_only_preserves_authorized_paths() {
    let fixture = Fixture::new();
    let clone = fixture.clone("one");
    let target = cache(&clone);
    let cleanup = fixture.cleanup(&|_, _| Ok(false));
    let mut report = Report::default();
    hand_writer::Pass {
        cleanup: &cleanup,
        pulls: &|_, _, _| Ok(closed()),
        config: Some(&fixture.config),
        apply: false,
        allow_local_origins: true,
        now: aged(),
    }
    .inspect(&fixture.roots, Mode::ClonesAndTargets, &mut report);
    assert_eq!(report.actions.len(), 2, "{report:?}");
    for (row, path) in report.actions.iter().zip([&target, &clone]) {
        assert!(row.starts_with(&format!("would remove {} bytes=", path.display())));
        assert!(path.exists());
    }
    assert_eq!(report.freed_bytes, 0);
    assert!(!fixture.state.join("cleanup.ndjson").exists());
}

/// Assert the reason belongs to this path, independent of the fixture name.
fn kept(report: &Report, path: &Path, reason: &str) {
    let prefix = format!("{}: ", path.display());
    assert!(
        report
            .skipped
            .iter()
            .filter_map(|row| row.strip_prefix(&prefix))
            .any(|detail| detail.starts_with(reason)),
        "expected {reason:?} for {} in {report:?}",
        path.display()
    );
}

/// Give the cleanup pass one completed pull for a fixture branch.
fn closed() -> Vec<Pull> {
    vec![Pull {
        number: 1,
        state: "CLOSED".into(),
        sha: "a".repeat(40),
    }]
}

/// Missing PR, publication and process authority retain the source with exact reasons.
#[test]
fn hand_writer_fails_closed_without_authority() {
    let fixture = Fixture::new();
    let denied = fixture.clone("one");
    let missing = fixture.clone("two");
    let remote = fixture.clone("three");
    let probe = fixture.clone("four");
    git(&remote, &["remote", "set-url", "origin", "./absent-origin"]);
    let cleanup = Cleanup {
        state: &fixture.state,
        guards: Guards::default(),
        units: vec![],
        refresh_guards: None,
        end: Instant::now() + Duration::from_secs(30),
        cargo_inventory: None,
        in_use: &|path, _| {
            if path == probe {
                Err(io::Error::other("inventory fixture unavailable"))
            } else {
                Ok(false)
            }
        },
    };
    let mut report = Report::default();
    fixture.inspect(
        &cleanup,
        Mode::ClonesAndTargets,
        &|_, branch, _| match branch {
            "topic-one" => Err(io::Error::other("reader offline")),
            "topic-two" => Ok(vec![]),
            _ => Ok(closed()),
        },
        &mut report,
    );
    assert!([&denied, &missing, &remote, &probe]
        .into_iter()
        .all(|path| path.exists()));
    kept(&report, &denied, "PR lookup unavailable: reader offline");
    kept(&report, &missing, "no merged or closed PR");
    kept(&report, &remote, "remote publication unavailable");
    kept(
        &report,
        &probe,
        "process inventory unavailable: inventory fixture unavailable",
    );
    assert!(report.error.is_some(), "{report:?}");
}

/// Pins and user units veto removal even when all Git and process evidence is clear.
#[test]
fn hand_writer_respects_pins_and_unit_references() {
    let fixture = Fixture::new();
    let pinned = fixture.clone("one");
    let unit = fixture.clone("two");
    let cleanup = Cleanup {
        state: &fixture.state,
        guards: Guards {
            pinned: vec![pinned.clone()],
            ..Guards::default()
        },
        units: vec![UnitRef {
            unit: "fixture.service".into(),
            path: unit.join("source"),
            exact: true,
        }],
        refresh_guards: None,
        end: Instant::now() + Duration::from_secs(30),
        cargo_inventory: None,
        in_use: &|_, _| Ok(false),
    };
    let mut report = Report::default();
    fixture.inspect(
        &cleanup,
        Mode::ClonesAndTargets,
        &|_, _, _| Ok(closed()),
        &mut report,
    );
    for path in [&pinned, &unit] {
        assert!(path.exists());
        kept(&report, path, "pinned or referenced by a run or user unit");
    }
}

/// Branch and HEAD identity are checked after the final process probe.
#[test]
fn hand_writer_preserves_branch_and_head_changes_at_unlink() {
    for args in [
        &["switch", "-c", "moved"][..],
        &["reset", "--hard", "refs/remotes/origin/main"],
    ] {
        let fixture = Fixture::new();
        let clone = fixture.clone("one");
        let probes = std::cell::Cell::new(0);
        let in_use = |path: &Path, _| {
            assert_eq!(path, clone);
            probes.set(probes.get() + 1);
            if probes.get() == 2 {
                git(path, args);
            }
            Ok(false)
        };
        let cleanup = fixture.cleanup(&in_use);
        let mut report = Report::default();
        fixture.inspect(
            &cleanup,
            Mode::ClonesAndTargets,
            &|_, _, _| Ok(closed()),
            &mut report,
        );
        assert!(probes.get() >= 2, "{args:?}: {report:?}");
        assert!(clone.exists(), "{report:?}");
        kept(&report, &clone, "branch or HEAD changed");
    }
}

#[path = "automatic_authority_tests.rs"]
mod authority_cases;

/// A writer's unreadable directory is a reported skip, while the next candidate is reclaimed.
#[test]
fn unreadable_writer_candidate_does_not_fail_the_pass() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let first = fixture.clone("a-unreadable");
    let blocked = cache(&first);
    let closed_dir = blocked.join("closed");
    fs::create_dir(&closed_dir).unwrap();
    let second = fixture.clone("z-readable");
    let idle = cache(&second);
    fs::set_permissions(&closed_dir, fs::Permissions::from_mode(0o0)).unwrap();
    let denied = fs::read_dir(&closed_dir).is_err();
    let cleanup = fixture.cleanup(&|_, _| Ok(false));
    let mut report = Report::default();
    fixture.inspect(
        &cleanup,
        Mode::ClonesAndTargets,
        &|_, _, _| Ok(vec![]),
        &mut report,
    );
    if closed_dir.exists() {
        fs::remove_dir(&closed_dir).unwrap();
    }
    if denied {
        assert!(blocked.is_dir(), "{report:?}");
        kept(&report, &blocked, "cleanup tree unavailable");
    }
    assert!(!idle.exists(), "{report:?}");
    assert!(report.error.is_none(), "{report:?}");
}

/// An npm recovery receipt does not occupy the Cargo parking slot.
#[test]
fn parked_node_modules_do_not_keep_idle_cargo_output() {
    let fixture = Fixture::new();
    let clone = fixture.clone("parked");
    let target = cache(&clone);
    let modules = clone.join("node_modules");
    fs::create_dir(&modules).unwrap();
    fs::write(clone.join(".git/info/exclude"), "node_modules/").unwrap();
    let id = crate::main_target::file_identity(&modules.metadata().unwrap());
    let interrupted = std::panic::catch_unwind(|| {
        let _ = crate::hand_writer_output::reclaim(
            &clone,
            &modules,
            id,
            false,
            None,
            || Ok(()),
            |_| panic!("stop after rename"),
        );
    });
    assert!(interrupted.is_err());
    let (_, parked) = crate::hand_writer_output::pending(&clone).unwrap().unwrap();
    let in_use = |path: &Path, _| Ok(path == clone);
    let cleanup = fixture.cleanup(&in_use);
    let mut report = Report::default();
    fixture.inspect(
        &cleanup,
        Mode::ClonesAndTargets,
        &|_, _, _| Ok(closed()),
        &mut report,
    );
    assert!(!target.exists(), "{report:?}");
    assert!(modules.is_dir() && !parked.exists(), "{report:?}");
}
