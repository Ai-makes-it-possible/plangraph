//! Local Git evidence exercised through the hand-writer cleanup pass.
use super::*;
use crate::executable_test_support;
use std::process::Command;

/// Run the named fixture with an isolated tool directory and its real Git fallback.
fn with_tools(child: &str, test: &str, dir: &Path, real_git: &Path) {
    let path = env::var_os("PATH").unwrap();
    let path =
        env::join_paths(std::iter::once(dir.to_path_buf()).chain(env::split_paths(&path))).unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", test])
        .env(child, "1")
        .env("PATH", path)
        .env("PG_TEST_REAL_GIT", real_git)
        .output()
        .unwrap();
    super::authority_cases::assert_child(output);
}

/// Locate the real Git executable before prepending fixture tools to PATH.
fn real_git() -> PathBuf {
    env::split_paths(&env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git"))
        .find(|file| file.is_file())
        .unwrap()
}

/// Hosted forms reach the pull query and local forms keep only their clone.
#[test]
fn hand_writer_reaper_classifies_origin_urls() {
    const CHILD: &str = "PG_TEST_HAND_WRITER_ORIGIN_URLS";
    if env::var_os(CHILD).is_none() {
        let tools = tempfile::tempdir().unwrap();
        executable_test_support::write_script(
            tools.path(),
            "gh",
            r#"#!/bin/sh
case " $* " in
    " pr list --state all --head topic-"*" --repo fixture.invalid/owner/repo --limit 1000 --json number,state,headRefOid,isCrossRepository ")
        printf '%s' '[{"number":1,"state":"OPEN","headRefOid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","isCrossRepository":false}]' ;;
    *) exit 1 ;;
esac
"#,
        );
        with_tools(
            CHILD,
            "automatic_reap::tests::git_cases::hand_writer_reaper_classifies_origin_urls",
            tools.path(),
            &real_git(),
        );
        return;
    }

    let fixture = Fixture::new();
    let local = fixture.seed.to_str().unwrap();
    let ssh_user = format!("git{}", '@');
    let cases = [
        ("scp", format!("{ssh_user}fixture.invalid:owner/repo"), true),
        (
            "https",
            "https://fixture.invalid/Owner/Repo.git".into(),
            true,
        ),
        (
            "ssh",
            format!("ssh://{ssh_user}fixture.invalid:22/owner/repo"),
            true,
        ),
        ("file", format!("file://{local}"), false),
        ("absolute", local.into(), false),
        ("relative", "../../seed".into(), false),
        ("relative-colon", "./dir:with-colon".into(), false),
        ("windows", r"C:\Owner\Repo.git".into(), false),
        ("windows-slash", "C:/Owner/Repo.git".into(), false),
    ];
    let candidates = cases.map(|(name, url, hosted)| {
        let clone = fixture.clone(name);
        git(&clone, &["remote", "set-url", "origin", &url]);
        let reason = if hosted {
            "open PR"
        } else {
            "origin has no hosted pull requests"
        };
        (clone, reason)
    });
    let cleanup = fixture.cleanup(&|_, _| panic!("a vetoed clone must skip process checks"));
    let mut report = Report::default();
    fixture.inspect(
        &cleanup,
        Mode::ClonesAndTargets,
        &crate::sweep_facts::origin_branch_pulls,
        &mut report,
    );
    for (clone, reason) in candidates {
        assert!(clone.exists(), "{clone:?}: {report:?}");
        kept(&report, &clone, reason);
    }
    assert!(report.error.is_none(), "{report:?}");
}

/// An unborn branch is a local skip even when Git lacks the newer show-ref option.
#[test]
fn hand_writer_reaper_skips_unborn_branches_with_older_git() {
    const CHILD: &str = "PG_TEST_HAND_WRITER_OLDER_GIT";
    if env::var_os(CHILD).is_none() {
        let tools = tempfile::tempdir().unwrap();
        executable_test_support::write_script(
            tools.path(),
            "git",
            r#"#!/bin/sh
if [ "$1" = show-ref ] && [ "$2" = --exists ]; then exit 129; fi
exec "$PG_TEST_REAL_GIT" "$@"
"#,
        );
        with_tools(
            CHILD,
            "automatic_reap::tests::git_cases::hand_writer_reaper_skips_unborn_branches_with_older_git",
            tools.path(),
            &real_git(),
        );
        return;
    }

    let fixture = Fixture::new();
    let unborn = fixture.roots[0].join("unborn");
    fs::create_dir(&unborn).unwrap();
    git(&unborn, &["init", "-b", "topic-unborn"]);
    let cleanup = fixture.cleanup(&|_, _| panic!("an unborn checkout must skip process checks"));
    let mut report = Report::default();
    fixture.inspect(
        &cleanup,
        Mode::ClonesAndTargets,
        &|_, _, _| panic!("an unborn checkout must skip pull queries"),
        &mut report,
    );
    assert!(report.error.is_none(), "{report:?}");
    kept(&report, &unborn, "unborn HEAD");
}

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
    let clone = fixture.clone("vanishing");
    let moved = fixture.tmp.path().join("moved");
    let in_use = |path: &Path, _| {
        assert_eq!(path, clone);
        fs::rename(path, &moved).unwrap();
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
    assert!(report.error.is_none(), "{report:?}");
    assert!(
        moved.join("source").exists() && report.actions.is_empty(),
        "{report:?}"
    );
    kept(
        &report,
        &clone,
        &io::Error::from_raw_os_error(libc::ENOENT).to_string(),
    );
}
