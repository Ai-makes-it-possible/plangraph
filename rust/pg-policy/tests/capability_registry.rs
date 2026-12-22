//! The capability registry: fragment merge, refusals, the old single file and the gate's output.
use pg_policy::capability_registry::load;
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

const HOME: &str = "capabilities.d/B9A-CAPABILITY-GATE-AND-DECISIVE-DUPLICATES.toml";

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
    load(sources(files)).unwrap_err().refusals.join("\n")
}

#[test]
fn fragments_and_unclaimed_legacy_tables_merge_in_any_input_order() {
    let (one, two, old) = (
        table("one", "a.md"),
        table("two", "b.md"),
        table("three", "c.md"),
    );
    let files = [
        ("capabilities.toml", old.as_str()),
        ("capabilities.d/B.toml", two.as_str()),
        ("capabilities.d/A.toml", one.as_str()),
    ];
    let registry = load(sources(&files)).unwrap();
    let whole: toml::Table = toml::from_str(&format!("{one}{two}{old}")).unwrap();
    assert_eq!(registry.tables, whole);
    assert_eq!(registry.legacy, ["three"]);
}

#[test]
fn a_second_declaration_names_both_files() {
    let same = table("cmd", "a.md");
    let changed = table("cmd", "b.md");
    let (a, b, old) = (
        "capabilities.d/A.toml",
        "capabilities.d/B.toml",
        "capabilities.toml",
    );
    for (second, text, advice) in [
        (b, &same, ""),
        (b, &changed, ""),
        (old, &same, " (same content)"),
        (
            old,
            &changed,
            " and differ: carry the newer text into capabilities.d/A.toml",
        ),
    ] {
        assert_eq!(
            refusals(&[(second, text), (a, &same)]),
            format!("{a} and {second} both declare `cmd`{advice}")
        );
    }
    let message = refusals(&[(a, "key = 1\n"), (b, "key = 2\n")]);
    assert!(message.contains("both declare `key`"), "{message}");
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
    let tools = "[mcp_tools]\nnames = []\n";
    assert!(load(sources(&[(HOME, tools)])).is_ok());
    assert!(load(sources(&[("capabilities.toml", tools)])).is_ok());
    assert_eq!(
        refusals(&[("capabilities.d/A.toml", tools)]),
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

#[test]
fn a_returning_legacy_table_passes_and_names_its_fragment() {
    let repo = Repo::new();
    repo.write("capabilities.toml", table("two", "docs/guide.md"));
    repo.commit("Declare two\n\nPlan-Item: plangraph:NEW-ITEM");
    let run = repo.check();
    run.passes();
    run.says("move `two` to capabilities.d/NEW-ITEM.toml\n");
    run.says("delete capabilities.toml (git rm capabilities.toml)");
}

#[test]
fn a_commit_without_one_item_is_named_for_the_reader() {
    let repo = Repo::new();
    repo.write("capabilities.toml", table("two", "docs/guide.md"));
    repo.commit("Declare two");
    let sha = repo.git(&["rev-parse", "--short=8", "HEAD"]);
    let run = repo.check();
    run.passes();
    run.says(&format!(
        "move `two` to capabilities.d/<ITEM>.toml, <ITEM> being the keeper item of commit {sha}"
    ));
    repo.write("capabilities.toml", table("three", "docs/guide.md"));
    repo.commit("Declare three\n\nPlan-Item: plangraph:FIRST\nPlan-Item: plangraph:SECOND");
    repo.check().says("(it names FIRST, SECOND)\n");
}

#[test]
fn a_merge_of_main_names_the_item_that_added_each_row() {
    let repo = Repo::new();
    let names = ["kept", "one", "three", "two"];
    let old: String = names.iter().map(|name| table(name, "a.md")).collect();
    repo.git(&["rm", "-rq", "capabilities.d"]);
    repo.write("capabilities.toml", &old);
    repo.commit("Old single file");
    repo.git(&["checkout", "-qb", "split"]);
    repo.git(&["rm", "-q", "capabilities.toml"]);
    // One fragment per table, as in the real split: a single copy would be seen as a rename.
    for (name, file) in names.iter().zip(["K", "A", "C", "B"]) {
        repo.write(&format!("capabilities.d/{file}.toml"), table(name, "a.md"));
    }
    repo.commit("Split\n\nPlan-Item: plangraph:SPLIT");
    repo.git(&["checkout", "-q", "main"]);
    let edited = old.replace(&table("kept", "a.md"), &table("kept", "b.md"));
    repo.write(
        "capabilities.toml",
        format!("{edited}{}", table("new", "n.md")),
    );
    repo.commit("Declare new\n\nPlan-Item: plangraph:MAIN-ITEM");
    repo.git(&["checkout", "-q", "split"]);
    let merge = repo.command().args(["merge", "main"]).output().unwrap();
    assert!(!merge.status.success(), "the deleted file must conflict");
    repo.commit("Merge main");
    let run = repo.run("main", "", &[], &[]);
    run.refuses(&[
        "capabilities.d/K.toml and capabilities.toml both declare `kept` and differ",
        "capabilities.d/A.toml and capabilities.toml both declare `one` (same content)",
        "capabilities.d/C.toml and capabilities.toml both declare `three` (same content)",
        "capabilities.d/B.toml and capabilities.toml both declare `two` (same content)",
    ]);
    run.says("move `new` to capabilities.d/MAIN-ITEM.toml\n");
}

#[test]
fn an_empty_or_repeating_legacy_file_fails_only_for_the_repeat() {
    let repo = Repo::new();
    repo.write("capabilities.toml", "");
    repo.commit("Empty file");
    let run = repo.check();
    run.passes();
    run.says("declares no table of its own: delete it");
    repo.write("capabilities.toml", table("one", "docs/guide.md"));
    repo.commit("Repeat one");
    let run = repo.check();
    run.refuses(&["capabilities.d/A.toml and capabilities.toml both declare `one`"]);
    run.says("declares no table of its own: delete it");
}

#[test]
fn an_unreadable_legacy_file_is_never_advised_away() {
    let repo = Repo::new();
    repo.write("capabilities.toml", "[\"open\n");
    repo.commit("Broken file");
    let run = repo.check();
    run.refuses(&["capabilities.toml: "]);
    assert!(!run.stdout.contains("git rm"), "{}", run.stdout);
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
fn a_subdirectory_reads_the_same_history_and_tree() {
    let repo = Repo::new();
    repo.write("capabilities.toml", table("two", "docs/guide.md"));
    repo.commit("Declare two\n\nPlan-Item: plangraph:NEW-ITEM");
    let run = repo.run("HEAD~1", "docs", &[], &[]);
    run.passes();
    run.says("move `two` to capabilities.d/NEW-ITEM.toml\n");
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
