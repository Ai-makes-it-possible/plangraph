//! Temporary Git remotes exercise the same cleanup path as the sweep service.
use super::*;
use crate::{git_test_support, shared_target::CACHEDIR_SIGNATURE, sweep_facts::Pull};

struct Fixture {
    tmp: tempfile::TempDir,
    roots: Vec<PathBuf>,
    state: PathBuf,
    seed: PathBuf,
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
        Self {
            tmp,
            roots: vec![root],
            state,
            seed,
        }
    }

    /// Make a branch with a distinct published commit so deleted remote refs matter.
    fn clone(&self, name: &str) -> PathBuf {
        let branch = format!("topic-{name}");
        let checkout = self.roots[0].join(name);
        git(
            &self.seed,
            &[
                "clone",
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

    /// Drive the scheduled pass with local authority fixtures and actual Git commands.
    fn reap(&self, mode: Mode, busy: Option<&Path>) -> Report {
        let cleanup = Cleanup {
            state: &self.state,
            guards: Guards::default(),
            units: vec![],
            end: Instant::now() + Duration::from_secs(30),
            in_use: &|path, _| Ok(busy.is_some_and(|reference| reference.starts_with(path))),
        };
        let mut report = Report::default();
        cleanup.hand_writers(
            &self.roots,
            mode,
            &|_, branch| {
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
    assert!(targets[1].exists() && targets[4].exists(), "{report:?}");
    assert!(!targets[2].exists() && !targets[3].exists(), "{report:?}");
    assert!(
        dirty.exists() && unpushed.exists() && stale.exists(),
        "{report:?}"
    );
    assert!(report.freed_bytes >= 3 * 512, "{report:?}");
    for reason in ["open PR", "dirty", "unpushed", "tracked"] {
        assert!(
            report.skipped.iter().any(|row| row.contains(reason)),
            "{report:?}"
        );
    }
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
    std::os::unix::fs::symlink(&external, fixture.roots[0].join("alias")).unwrap();

    let report = fixture.reap(Mode::ClonesAndTargets, Some(&target.join("artifact")));
    assert!(report.actions.is_empty(), "{report:?}");
    assert!(target.exists() && subdir.exists() && external.exists());
    for reason in ["in use", "protected project", "plain directory"] {
        assert!(
            report.skipped.iter().any(|row| row.contains(reason)),
            "{report:?}"
        );
    }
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
