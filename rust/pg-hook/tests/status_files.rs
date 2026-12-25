#![cfg(unix)]
//! Exercise the every-PR gate and repository ignore rules through real Git diffs.

use std::path::Path;
use std::process::Output;

fn git(root: &Path, args: &[&str]) -> Output {
    pg_worker_core::git_test_support::command(root)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap()
}

#[test]
fn ignored_notes_and_forced_or_renamed_additions() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (name, rename) in [
        ("STATUS-x.txt", false),
        ("nested/STATUS-x.txt", false),
        ("nested/STATUS-renamed.txt", true),
        ("nested/STATUS-line\nbreak.txt", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(git(root, &["init", "-b", "main"]).status.success());
        assert!(git(root, &["config", "core.hooksPath", "/dev/null"])
            .status
            .success());
        std::fs::copy(source.join(".gitignore"), root.join(".gitignore")).unwrap();
        std::fs::write(root.join("ordinary.txt"), "existing file\n").unwrap();
        assert!(git(root, &["add", "."]).status.success());
        assert!(git(root, &["commit", "-m", "base"]).status.success());
        assert!(git(root, &["branch", "base"]).status.success());
        std::fs::create_dir(root.join("nested")).unwrap();
        std::fs::write(root.join(name), "existing file\n").unwrap();
        let status = git(root, &["status", "--porcelain"]);
        assert!(status.stdout.is_empty(), "{status:?}");
        assert!(git(root, &["add", "-f", name]).status.success());
        if rename {
            assert!(git(root, &["rm", "ordinary.txt"]).status.success());
        }
        assert!(
            git(root, &["commit", "-m", "note\n\nChangelog: skip (fixture)"])
                .status
                .success()
        );
        let result = pg_worker_core::changelog_docs::check(root, "base", "HEAD", None).unwrap();
        assert!(
            result.problems.iter().any(|problem| problem
                .contains(&format!("writer status file must not be committed: {name}"))),
            "{:?}",
            result.problems
        );
        assert!(git(root, &["rm", name]).status.success());
        assert!(git(
            root,
            &["commit", "-m", "remove\n\nChangelog: skip (fixture)"]
        )
        .status
        .success());
        let result = pg_worker_core::changelog_docs::check(root, "HEAD~1", "HEAD", None).unwrap();
        assert!(result.problems.is_empty(), "{:?}", result.problems);
        let full_range = pg_worker_core::changelog_docs::check(root, "base", "HEAD", None).unwrap();
        assert!(full_range.problems.iter().any(|problem| problem
            .contains(&format!("writer status file must not be committed: {name}"))));
    }
}

/// Dispatch uses the default main base, so the first lane commit can carry the fragment.
#[test]
fn dispatch_changelog_checks_the_whole_lane() {
    let job = workflow_job("changelog-docs");
    assert!(!job.contains("HEAD~1"), "{job}");
    assert!(job.contains(concat!(
        "        if: ${{ github.event_name == 'workflow_dispatch' }}\n",
        "        run: git fetch origin main:refs/remotes/origin/main"
    )));
    assert!(job.lines().any(|line| line
        == concat!(
        "          CHANGELOG_BASE: ${{ github.event_name == 'workflow_dispatch' && ",
        "github.ref_name == 'main' && needs.select.outputs.base || github.event_name == 'push' && ",
        "github.event.before != '0000000000000000000000000000000000000000' && ",
        "github.event.before || github.event.merge_group.base_sha || '' }}"
    )));

    for has_fragment in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| {
            let output = git(root, args);
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        run(&["init", "-b", "main", "--template="]);
        run(&["commit", "--allow-empty", "-m", "base"]);
        let base = run(&["rev-parse", "HEAD"]);
        run(&["switch", "-c", "lane"]);
        if has_fragment {
            std::fs::create_dir(root.join("changelog.d")).unwrap();
            std::fs::write(root.join("changelog.d/lane.md"), "- Lane change\n").unwrap();
            run(&["add", "changelog.d/lane.md"]);
        }
        run(&["commit", "--allow-empty", "-m", "start lane"]);
        std::fs::write(root.join("code.rs"), "fn example() {}\n").unwrap();
        run(&["add", "code.rs"]);
        run(&["commit", "-m", "finish lane"]);
        run(&["switch", "main"]);
        run(&["commit", "--allow-empty", "-m", "main advances"]);
        run(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        run(&["switch", "lane"]);
        assert_eq!(run(&["merge-base", "HEAD", "origin/main"]), base);
        let result =
            pg_worker_core::changelog_docs::check(root, "origin/main", "HEAD", None).unwrap();
        assert_eq!(
            result.problems.is_empty(),
            has_fragment,
            "{:?}",
            result.problems
        );
        if !has_fragment {
            assert!(result
                .problems
                .iter()
                .any(|problem| problem.contains("changelog.d")));
        }
    }
}

/// Read one top-level job from the checked-in workflow's indented job list.
fn workflow_job(name: &str) -> &'static str {
    let workflow = include_str!("../../../.github/workflows/tests.yml");
    let start = workflow.split_once(&format!("\n  {name}:\n")).unwrap().1;
    let next = start
        .match_indices("\n  ")
        .find(|(index, _)| {
            let line = start[index + 3..].lines().next().unwrap_or_default();
            !line.starts_with([' ', '#']) && line.ends_with(':')
        })
        .map_or(start.len(), |(index, _)| index);
    &start[..next]
}

/// Keep the always-on jobs gated by select and preserve the file-size ratchet.
#[test]
fn test_workflow_gate_needs_every_always_job() {
    let always = pg_worker_core::ci_docs_only::ALWAYS;
    let gate = workflow_job("ci-gate");
    let dependencies = gate
        .lines()
        .find_map(|line| line.strip_prefix("    needs: ["))
        .unwrap()
        .strip_suffix(']')
        .unwrap();
    for name in always {
        assert!(dependencies.split(", ").any(|item| item == name), "{name}");
        let job = workflow_job(name);
        assert!(
            job.lines().any(|line| line == "    needs: select"),
            "{name}"
        );
        let expected = if name == "changelog-docs" {
            concat!(
                "    if: ${{ !cancelled() && needs.select.outputs.schedule-idle != 'true' && ",
                "needs.select.result != 'skipped' && ",
                "(github.event_name == 'pull_request' || needs.select.outputs.duplicate == '') }}"
            )
        } else {
            concat!(
                "    if: ${{ !cancelled() && needs.select.outputs.schedule-idle != 'true' ",
                "&& needs.select.outputs.duplicate == '' ",
                "&& needs.select.result != 'skipped' }}"
            )
        };
        assert_eq!(
            job.lines().find(|line| line.starts_with("    if: ")),
            Some(expected),
            "{name}"
        );
    }
    // Pin the shared select condition for the jobs depending on it.
    assert!(workflow_job("select").lines().any(|line| line
        == concat!(
            "    if: &run-suites ${{ !(github.event_name == 'pull_request' && ",
            "github.event.pull_request.draft && startsWith(github.head_ref, 'lane/') && ",
            "!github.event.changes.base) && !(github.event_name == 'pull_request' && ",
            "github.event.action == 'edited' && !github.event.changes.base && ",
            "(github.event.changes.body || github.event.changes.title)) }}"
        )));
    let size = workflow_job("file-size");
    assert!(size.lines().any(|line| line
        == concat!(
            "          FILESIZE_REQUIRE_BASE: ${{ github.event.merge_group.base_sha || ",
            "github.event_name == 'workflow_dispatch' && github.ref_name == 'main' && ",
            "needs.select.outputs.base || github.event_name == 'push' && ",
        "github.event.before != '0000000000000000000000000000000000000000' && ",
        "github.event.before || github.event_name == 'pull_request' && 'origin/main' || 'HEAD~1' }}"
    )));
    for job in [size, workflow_job("changelog-docs")] {
        assert!(job.contains("      - uses: actions/checkout@v4\n        with: {fetch-depth: 0}"));
    }
}
