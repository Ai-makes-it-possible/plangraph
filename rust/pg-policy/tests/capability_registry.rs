//! `capabilities.toml` and the fragments under `capabilities.d/` are one registry, read by the
//! changelog gate.
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const BASE_ROW: &str = "[\"plangraph base command\"]\ndocumentation = \"docs/guide.md\"\n";

struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        repo.git(&["init", "-q", "-b", "main"]);
        repo.write("docs/guide.md", "Guide\n");
        repo.write("capabilities.toml", BASE_ROW);
        repo.write("capabilities.d/README.md", "One file per change.\n");
        repo.commit("Base");
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(self.0.path())
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@localhost")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@localhost")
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
        // Only the registry is under test here, not the changelog rule of the same gate.
        let message = format!("{message}\n\nChangelog: skip (fixture)");
        self.git(&["commit", "-qm", &message]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn fragment(&self, item: &str, command: &str) {
        self.write(
            format!("capabilities.d/{item}.toml"),
            &format!("[\"{command}\"]\ndocumentation = \"docs/guide.md\"\n"),
        );
    }

    /// Run the gate over everything since the first commit and return its exit code and output.
    fn gate(&self, extra: &[&str]) -> (Option<i32>, String) {
        let base = self.git(&["rev-list", "--max-parents=0", "HEAD"]);
        let Output { status, stdout, .. } = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
            .args(["--check-changelog-docs", "--base", &base, "--cwd"])
            .arg(self.0.path())
            .args(extra)
            .output()
            .unwrap();
        (status.code(), String::from_utf8_lossy(&stdout).into_owned())
    }

    fn refused(&self, expected: &[&str]) {
        let (code, output) = self.gate(&[]);
        assert_eq!(code, Some(1), "{output}");
        for text in expected {
            assert!(output.contains(text), "missing {text:?} in {output}");
        }
    }

    fn passes(&self) {
        let (code, output) = self.gate(&[]);
        assert_eq!(code, Some(0), "{output}");
    }
}

#[test]
fn two_fragments_with_different_commands_pass_together() {
    let repo = Repo::new();
    repo.fragment("ITEM-A", "plangraph a");
    repo.fragment("ITEM-B-2", "plangraph b");
    repo.commit("Declare");
    repo.passes();
}

#[test]
fn a_command_in_the_base_file_and_a_fragment_is_refused_with_both_paths() {
    let repo = Repo::new();
    repo.fragment("ITEM-A", "plangraph base command");
    repo.commit("Declare again");
    repo.refused(&[
        "capabilities.toml and capabilities.d/ITEM-A.toml both declare `plangraph base command`",
    ]);
    let (code, output) = repo.gate(&["--warn-only"]);
    assert_eq!(code, Some(0), "{output}");
    assert!(output.contains("both declare"), "{output}");
}

#[test]
fn a_command_in_two_fragments_is_refused_with_both_paths() {
    let repo = Repo::new();
    repo.fragment("ITEM-A", "plangraph same");
    repo.fragment("ITEM-B", "plangraph same");
    repo.commit("Declare twice");
    repo.refused(&[
        "capabilities.d/ITEM-A.toml and capabilities.d/ITEM-B.toml both declare `plangraph same`",
    ]);
}

#[test]
fn a_fragment_that_is_not_a_declaration_file_is_refused() {
    let repo = Repo::new();
    repo.write("capabilities.d/BROKEN.toml", "[\"plangraph broken\"\n");
    repo.write("capabilities.d/BARE.toml", "name = 1\n");
    repo.write("capabilities.d/EMPTY-DOC.toml", "[mcp_tools]\nx = \"y\"\n");
    repo.write("capabilities.d/deeper/ITEM.toml", BASE_ROW);
    repo.write("capabilities.d/notes.txt", "notes\n");
    repo.commit("Break");
    repo.refused(&[
        "capabilities.d/BROKEN.toml: ",
        "capabilities.d/BARE.toml: `name` is not a table with a `documentation` string",
        "capabilities.d/EMPTY-DOC.toml: `mcp_tools` is not a table",
        "capabilities.d/deeper/ITEM.toml: capabilities.d/ holds only",
        "capabilities.d/notes.txt: capabilities.d/ holds only",
    ]);
}

#[cfg(unix)]
#[test]
fn a_linked_fragment_is_refused() {
    let repo = Repo::new();
    std::os::unix::fs::symlink(
        "../capabilities.toml",
        repo.0.path().join("capabilities.d/LINK.toml"),
    )
    .unwrap();
    repo.commit("Link");
    repo.refused(&["capabilities.d/LINK.toml: not a regular file"]);
}

#[test]
fn branches_that_each_add_a_fragment_merge_without_conflict() {
    let repo = Repo::new();
    for (branch, item) in [("one", "ITEM-A"), ("two", "ITEM-B")] {
        repo.git(&["checkout", "-q", "-b", branch, "main"]);
        repo.fragment(item, &format!("plangraph {branch}"));
        repo.commit("Declare");
    }
    repo.git(&["merge", "-q", "--no-edit", "one"]);
    repo.passes();
}
