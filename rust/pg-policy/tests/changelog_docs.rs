use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        repo.git(&["init", "-q"]);
        repo.write("docs/guide.md", "Guide\n");
        repo.write("src/a.rs", "// original\n");
        repo.write(".docs-map", "src/** -> docs/guide.md\n");
        repo.commit("Base");
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(self.0.path())
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().into()
    }

    fn write(&self, path: impl AsRef<Path>, content: &str) {
        let path = self.0.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn check(&self, base: &str, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_pg-policy"))
            .args([
                "--check-changelog-docs",
                "--base",
                base,
                "--today",
                "2026-12-18",
                "--cwd",
            ])
            .arg(self.0.path())
            .args(extra)
            .output()
            .unwrap()
    }
}

#[test]
fn committed_legacy_rule_still_applies_at_fragment_cutover() {
    let repo = Repo::new();
    let base = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["rm", ".docs-map"]);
    repo.write("docs-map.d/policy", "# enforce-after: 2099-01-01\n");
    repo.commit("Adopt fragments");
    repo.write("src/a.rs", "// changed\n");
    repo.write("changelog.d/ITEM.md", "- Changed the fixture.\n");
    repo.commit("Update source");
    repo.write("docs/guide.md", "Uncommitted change\n");
    let result = repo.check(&base, &[]);
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("src/a.rs matches 'src/**'"), "{stdout}");
    repo.commit("Update guide");
    assert!(repo.check(&base, &[]).status.success());
}

#[test]
fn a_mapping_that_came_to_the_base_after_the_branch_point_applies() {
    let repo = Repo::new();
    repo.write("lib/c.rs", "// original\n");
    let branch_point = repo.commit("Add unmapped source");
    repo.write("lib/c.rs", "// changed\n");
    repo.write("changelog.d/ITEM.md", "- Changed the fixture.\n");
    let head = repo.commit("Change source");
    repo.git(&["switch", "-qc", "moved", &branch_point]);
    repo.write(
        ".docs-map",
        "src/** -> docs/guide.md\nlib/** -> docs/guide.md\n",
    );
    repo.commit("Map the library");
    let result = repo.check("moved", &["--head", &head]);
    let text = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(1), "{text}");
    assert!(text.contains("lib/c.rs matches 'lib/**'"), "{text}");

    repo.write("lib/c.rs", "// moved\n");
    repo.commit("Change the same line");
    let result = repo.check("moved", &["--head", &head]);
    let text = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(1), "{text}");
    assert!(
        text.contains("merge conflict between base and head in: lib/c.rs"),
        "{text}"
    );
}

#[test]
fn a_file_the_base_renamed_is_judged_under_its_name_after_the_merge() {
    let repo = Repo::new();
    // Enough unchanged lines that Git still sees a rename after the branch's edit.
    repo.write("src/a.rs", "// one\n// two\n// three\n// four\n// five\n");
    let branch_point = repo.commit("Add source");
    repo.write(
        "src/a.rs",
        "// one\n// two\n// three\n// four\n// changed\n",
    );
    repo.write("changelog.d/ITEM.md", "- Changed the fixture.\n");
    let head = repo.commit("Change source");
    repo.git(&["switch", "-qc", "moved", &branch_point]);
    repo.git(&["mv", "src/a.rs", "src/b.rs"]);
    repo.commit("Rename source");
    let result = repo.check("moved", &["--head", &head]);
    let text = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(1), "{text}");
    assert!(text.contains("src/b.rs matches 'src/**'"), "{text}");
    assert!(!text.contains("src/a.rs"), "{text}");
}

#[test]
fn a_conflict_without_a_named_file_says_so() {
    let repo = Repo::new();
    repo.write("old/x", "x1\nx2\nx3\n");
    repo.write("old/y", "y1\ny2\ny3\n");
    let branch_point = repo.commit("Add a folder");
    repo.write("old/z", "z\n");
    let head = repo.commit("Add to the folder");
    repo.git(&["switch", "-qc", "moved", &branch_point]);
    // Git cannot tell where the folder went when its files are split evenly.
    fs::create_dir(repo.0.path().join("one")).unwrap();
    fs::create_dir(repo.0.path().join("two")).unwrap();
    repo.git(&["mv", "old/x", "one/x"]);
    repo.git(&["mv", "old/y", "two/y"]);
    repo.commit("Split the folder");
    let result = repo.check("moved", &["--head", &head]);
    let text = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(1), "{text}");
    assert!(
        text.trim_end()
            .ends_with("merge conflict between base and head, Git names no file"),
        "{text}"
    );
}

#[test]
fn fragmented_policy_cannot_be_removed_or_replaced_by_legacy() {
    let repo = Repo::new();
    repo.git(&["rm", ".docs-map"]);
    repo.write("docs-map.d/policy", "# enforce-after: 2026-11-08\n");
    let base = repo.commit("Adopt fragments");
    repo.git(&["rm", "docs-map.d/policy"]);
    repo.write(".docs-map", "src/** -> docs/guide.md\n");
    repo.commit("Drop fragment policy");
    let result = repo.check(&base, &[]);
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("docs-map.d/policy"), "{stdout}");
}

#[test]
fn validates_targets_and_hashes_at_the_committed_revision() {
    let repo = Repo::new();
    let base = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["rm", ".docs-map"]);
    repo.write("docs-map.d/policy", "# enforce-after: 2026-11-08\n");
    repo.write("docs-map.d/wrong.map", "src/** -> docs/missing.md\n");
    let head = repo.commit("Adopt invalid fragments");
    repo.write("docs/missing.md", "Only in worktree\n");
    let result = repo.check(&base, &[]);
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(1), "{stdout}");
    for needle in ["docs-map.d/wrong.map:1", "docs/missing.md", &head[..8]] {
        assert!(stdout.contains(needle), "{stdout}");
    }
}

#[test]
fn coverage_ratchet_names_new_unmapped_source_and_refuses_allowlisting_it() {
    let repo = Repo::new();
    repo.git(&["rm", ".docs-map"]);
    repo.write("docs-map.d/policy", "# enforce-after: 2026-11-08\n");
    repo.write("docs-map.d/unmapped.json", "[\"src/a.rs\"]\n");
    let base = repo.commit("Record existing coverage gap");
    repo.write("src/new.rs", "// new source\n");
    repo.write("src/new.css", "body {}\n");
    repo.write("changelog.d/ITEM.md", "- Added source.\n");
    repo.commit("Add unmapped source");
    let result = repo.check(&base, &[]);
    let text = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(1), "{text}");
    assert!(text.contains("unmapped source: src/new.rs"), "{text}");
    assert!(text.contains("unmapped source: src/new.css"), "{text}");

    repo.write(
        "docs-map.d/unmapped.json",
        "[\"src/a.rs\",\"src/new.rs\"]\n",
    );
    repo.commit("Attempt to increase the baseline");
    let result = repo.check(&base, &[]);
    let text = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(1), "{text}");
    assert!(text.contains("ratchet grew: src/new.rs"), "{text}");
}

#[cfg(unix)]
/// Keep the gate fail-closed when required Git enumeration or policy reads fail.
#[test]
fn git_failure_in_commit_enumeration_or_docs_map_fails_without_a_green_summary() {
    let repo = Repo::new();
    let base = repo.git(&["rev-parse", "HEAD"]);
    repo.write("src/a.rs", "// changed\n");
    repo.commit("Change source");
    let tools = tempfile::tempdir().unwrap();
    let shim = pg_worker_core::executable_test_support::write_script(
        tools.path(), "git",
        "#!/bin/sh\nif [ \"$2\" = \"$PG_FAIL_GIT\" ]; then echo 'fatal: injected failure' >&2; exit 128; fi\nexec \"$PG_REAL_GIT\" \"$@\"\n",
    );
    let path = std::env::var_os("PATH").unwrap();
    let real_git = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|file| file.is_file())
        .unwrap();
    let path = std::env::join_paths(
        std::iter::once(shim.parent().unwrap().to_owned()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    for operation in ["rev-list", "diff-tree", "log", "ls-tree"] {
        for warn_only in [false, true] {
            let mut command = Command::new(env!("CARGO_BIN_EXE_pg-policy"));
            command
                .current_dir(repo.0.path())
                .env("PATH", &path)
                .env("PG_FAIL_GIT", operation)
                .env("PG_REAL_GIT", &real_git)
                .args(["--check-changelog-docs", "--base", &base]);
            if warn_only {
                command.arg("--warn-only");
            }
            let result = command.output().unwrap();
            let stdout = String::from_utf8_lossy(&result.stdout);
            assert_eq!(
                result.status.code(),
                Some(i32::from(!warn_only)),
                "{stdout}"
            );
            assert!(stdout.contains("injected failure"), "{operation}: {stdout}");
            assert!(
                !stdout.contains("check-changelog-docs: ok"),
                "{operation}: {stdout}"
            );
            if operation == "ls-tree" {
                assert!(stdout.contains(".docs-map at merge-base"), "{stdout}");
            }
        }
    }
}
