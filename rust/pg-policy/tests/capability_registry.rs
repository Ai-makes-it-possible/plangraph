//! The capability registry: fragment merge, refusals, the removed single file and the gate's output.
use pg_policy::capability_registry::load;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const HOME: &str = "capabilities.d/B9A-CAPABILITY-GATE-AND-DECISIVE-DUPLICATES.toml";
const TOOLS: &str = "[mcp_tools]\nnames = []\n";

fn sources(files: &[(&str, &str)]) -> Vec<(String, String)> {
    files
        .iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect()
}

fn table(name: &str, documentation: &str) -> String {
    format!("[\"{name}\"]\ndocumentation = \"{documentation}\"\n")
}

fn refusals(files: &[(&str, &str)]) -> String {
    load(sources(files)).unwrap_err().join("\n")
}

#[test]
fn fragments_merge_in_any_input_order() {
    let (one, two) = (table("one", "a.md"), table("two", "b.md"));
    let files = [
        ("capabilities.d/B.toml", two.as_str()),
        ("capabilities.d/A.toml", one.as_str()),
    ];
    let tables = load(sources(&files)).unwrap();
    let whole: toml::Table = toml::from_str(&format!("{one}{two}")).unwrap();
    assert_eq!(tables, whole);
}

#[test]
fn a_second_declaration_names_both_files() {
    let same = table("cmd", "a.md");
    let changed = table("cmd", "b.md");
    let (a, b) = ("capabilities.d/A.toml", "capabilities.d/B.toml");
    for text in [&same, &changed] {
        assert_eq!(
            refusals(&[(b, text), (a, &same)]),
            format!("{a} and {b} both declare `cmd`")
        );
    }
    let message = refusals(&[(a, "key = 1\n"), (b, "key = 2\n")]);
    assert!(message.contains("both declare `key`"), "{message}");
    assert_eq!(
        refusals(&[(HOME, TOOLS), (a, TOOLS)]),
        format!("{a}: [mcp_tools] belongs in {HOME}\n{a} and {HOME} both declare `mcp_tools`")
    );
    let message = refusals(&[(a, TOOLS), (b, TOOLS)]);
    assert!(
        message.ends_with(&format!("{a} and {b} both declare `mcp_tools`")),
        "{message}"
    );
}

#[test]
fn unreadable_and_misplaced_sources_are_refused_by_path() {
    for path in [
        "capabilities.d/README.md",
        "capabilities.d/nested/A.toml",
        "capabilities.d",
        "capabilities.d/.toml",
        "capabilities.d/..toml",
        "capabilities.d/.hidden.toml",
        "capabilities.d/two words.toml",
    ] {
        let message = refusals(&[(path, "")]);
        assert!(message.starts_with(&format!("{path}:")), "{message}");
    }
    let message = refusals(&[("capabilities.d/A.toml", "[\"open\n")]);
    assert!(message.starts_with("capabilities.d/A.toml:"), "{message}");
}

#[test]
fn mcp_tools_has_one_home_fragment() {
    assert!(load(sources(&[(HOME, TOOLS)])).is_ok());
    assert_eq!(
        refusals(&[("capabilities.d/A.toml", TOOLS)]),
        format!("capabilities.d/A.toml: [mcp_tools] belongs in {HOME}")
    );
}

struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        repo.git(&["init", "-q", "-b", "main"]);
        repo.write("docs/guide.md", "Guide\n");
        repo.write("capabilities.d/A.toml", &table("one", "docs/guide.md"));
        repo.commit("Base");
        repo
    }

    fn command(&self) -> Command {
        let mut command = Command::new("git");
        command
            .current_dir(self.0.path())
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid");
        command
    }

    fn git(&self, args: &[&str]) -> String {
        let output = self.command().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.0.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// Commit the working tree together with a changelog fragment, so the changelog gate passes.
    fn commit(&self, message: &str) {
        let count = fs::read_dir(self.0.path().join("changelog.d")).map_or(0, |d| d.count());
        self.write(&format!("changelog.d/C{count}.md"), "- Changed.\n");
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }

    /// Commit one index entry of any mode, without a working tree file.
    fn commit_entry(&self, mode: &str, object: &str, path: &str) {
        self.write("changelog.d/ENTRY.md", "- Added an entry.\n");
        self.git(&["add", "changelog.d"]);
        let entry = format!("{mode},{object},{path}");
        self.git(&["update-index", "--add", "--cacheinfo", &entry]);
        self.git(&["commit", "-qm", "Add an entry"]);
    }

    fn blob(&self, content: &str) -> String {
        let mut child = self
            .command()
            .args(["hash-object", "-w", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(content.as_bytes()).unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn run(&self, base: &str, cwd: &str, extra: &[&str], env: &[(&str, &str)]) -> Run {
        let output = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
            .args(["--check-changelog-docs", "--base", base, "--cwd"])
            .arg(self.0.path().join(cwd))
            .args(extra)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        Run {
            code: output.status.code(),
            stdout: String::from_utf8(output.stdout).unwrap(),
        }
    }

    fn check(&self) -> Run {
        self.run("HEAD~1", "", &[], &[])
    }
}

struct Run {
    code: Option<i32>,
    stdout: String,
}

impl Run {
    fn passes(&self) -> &str {
        assert_eq!(self.code, Some(0), "{}", self.stdout);
        &self.stdout
    }

    /// The gate failed for exactly these reasons, each given by its start.
    fn refuses(&self, expected: &[&str]) {
        assert_eq!(self.code, Some(1), "{}", self.stdout);
        let found: Vec<_> = self
            .stdout
            .lines()
            .filter_map(|line| line.strip_prefix("FAIL: "))
            .collect();
        assert_eq!(found.len(), expected.len(), "{}", self.stdout);
        for (line, start) in found.iter().zip(expected) {
            assert!(line.starts_with(start), "{}", self.stdout);
        }
    }

    fn says(&self, text: &str) {
        assert!(self.stdout.contains(text), "{text:?} in {}", self.stdout);
    }
}

const TWICE: &str = "capabilities.d/A.toml and capabilities.d/B.toml both declare `one`";
const GONE: &str = "capabilities.toml is gone: put each table of your change into \
                    capabilities.d/<ITEM>.toml and delete the file (docs/ci-gate.md)";

#[test]
fn a_returning_old_file_is_refused_whatever_it_holds() {
    let new = table("two", "docs/guide.md");
    let repeated = table("one", "docs/guide.md");
    for content in [new.as_str(), &repeated, "", "[\"open\n"] {
        let repo = Repo::new();
        repo.write("capabilities.toml", content);
        repo.commit("Bring the file back\n\nPlan-Item: plangraph:NEW-ITEM");
        let run = repo.check();
        run.refuses(&[GONE]);
        run.says(&format!("FAIL: {GONE}\n"));
        let run = repo.run("HEAD~1", "", &["--warn-only"], &[]);
        run.passes();
        run.says(&format!("warning: {GONE}\n"));
    }
    let repo = Repo::new();
    let target = repo.blob("capabilities.d/A.toml");
    repo.commit_entry("120000", &target, "capabilities.toml");
    repo.check().refuses(&[GONE]);
}

#[test]
fn deleting_the_returned_file_passes() {
    let repo = Repo::new();
    repo.write("capabilities.toml", table("two", "docs/guide.md"));
    repo.commit("Bring the file back");
    repo.git(&["rm", "-q", "capabilities.toml"]);
    repo.commit("Delete it");
    let run = repo.run("HEAD~2", "", &[], &[]);
    assert!(!run.passes().contains("is gone"), "{}", run.stdout);
}

#[test]
fn a_committed_duplicate_fails_and_only_warns_when_asked() {
    let repo = Repo::new();
    repo.write("capabilities.d/B.toml", table("one", "docs/guide.md"));
    repo.commit("Declare one again");
    repo.check().refuses(&[TWICE]);
    let run = repo.run("HEAD~1", "", &["--warn-only"], &[]);
    run.passes();
    run.says(&format!("warning: {TWICE}"));
}

#[test]
fn invalid_utf8_is_a_finding_like_any_other() {
    let repo = Repo::new();
    repo.write("capabilities.d/B.toml", b"# \xff\n");
    repo.commit("Declare bytes");
    let finding = "capabilities.d/B.toml: not valid UTF-8";
    repo.check().refuses(&[finding]);
    let run = repo.run("HEAD~1", "", &["--warn-only"], &[]);
    run.passes();
    run.says(&format!("warning: {finding}"));
}

#[test]
fn links_and_submodules_are_refused_without_being_read() {
    let repo = Repo::new();
    let target = repo.blob("linked=1");
    repo.commit_entry("120000", &target, "capabilities.d/L.toml");
    repo.check()
        .refuses(&["capabilities.d/L.toml: not a regular file (git mode 120000)"]);
    let repo = Repo::new();
    let commit = repo.git(&["rev-parse", "HEAD"]);
    repo.commit_entry("160000", &commit, "capabilities.d/S.toml");
    repo.check()
        .refuses(&["capabilities.d/S.toml: not a regular file (git mode 160000)"]);
}

#[test]
fn a_subdirectory_reads_the_same_tree() {
    let repo = Repo::new();
    repo.write("capabilities.d/B.toml", table("one", "docs/guide.md"));
    repo.write("capabilities.toml", "");
    repo.commit("Declare one again and bring the file back");
    repo.run("HEAD~1", "docs", &[], &[]).refuses(&[GONE, TWICE]);
}

#[test]
fn a_git_call_without_arguments_is_an_error() {
    let result = pg_worker_core::changelog_docs::git_bytes(Path::new("."), &[]);
    assert!(result.is_err());
}

#[test]
fn inherited_git_controls_and_replacements_change_nothing() {
    let repo = Repo::new();
    repo.write("capabilities.d/B.toml", table("one", "docs/guide.md"));
    repo.commit("Declare one again");
    let elsewhere = [
        ("GIT_DIR", "absent"),
        ("GIT_OBJECT_DIRECTORY", "absent-objects"),
    ];
    repo.run("HEAD~1", "", &[], &elsewhere).refuses(&[TWICE]);
    let committed = repo.git(&["rev-parse", "HEAD:capabilities.d/B.toml"]);
    let other = repo.blob(&table("other", "docs/guide.md"));
    repo.git(&["replace", "-f", &committed, &other]);
    repo.check().refuses(&[TWICE]);
}
