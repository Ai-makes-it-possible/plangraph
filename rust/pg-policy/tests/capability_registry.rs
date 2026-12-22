//! The capability registry: fragment merge, refusals, the legacy file and the gate's output.
use pg_policy::capability_registry::{load, Registry};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

/// The parse of the `capabilities.toml` that the fragments replaced, at the migration base.
/// One inline table per line: a verbatim copy looks like a rename to git, which would then merge
/// an open branch's new rows into this fixture instead of reporting the deleted file.
const BASE: &str = include_str!("fixtures/capability_registry/base-parse.toml");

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

/// Read the registry of this checkout the way the gate reads a committed tree.
fn checkout_registry() -> Registry {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files: Vec<_> = fs::read_dir(root.join("capabilities.d"))
        .expect("capabilities.d holds the registry")
        .map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            format!("capabilities.d/{name}")
        })
        .collect();
    if root.join("capabilities.toml").exists() {
        files.push("capabilities.toml".into());
    }
    let files = files
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(root.join(&path)).unwrap();
            (path, text)
        })
        .collect();
    load(files).unwrap_or_else(|refusals| panic!("{}", refusals.join("\n")))
}

#[test]
fn every_base_declaration_parses_the_same_from_the_fragments() {
    let base: toml::Table = toml::from_str(BASE).unwrap();
    assert_eq!(base.len(), 149);
    assert!(
        !BASE.lines().any(|line| line.starts_with('[')),
        "keep the inline form"
    );
    let merged = checkout_registry().tables;
    for (name, declaration) in &base {
        assert_eq!(merged.get(name), Some(declaration), "[\"{name}\"]");
    }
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
    for (first, second, text) in [
        ("capabilities.d/A.toml", "capabilities.d/B.toml", &same),
        ("capabilities.d/A.toml", "capabilities.d/B.toml", &changed),
        ("capabilities.d/A.toml", "capabilities.toml", &same),
        ("capabilities.d/A.toml", "capabilities.toml", &changed),
    ] {
        let message = refusals(&[(second, text), (first, &same)]);
        assert!(
            message.contains(&format!("{first} and {second} both declare `cmd`")),
            "{message}"
        );
    }
    let message = refusals(&[
        ("capabilities.d/A.toml", "key = 1\n"),
        ("capabilities.d/B.toml", "key = 2\n"),
    ]);
    assert!(message.contains("both declare `key`"), "{message}");
}

#[test]
fn unreadable_and_misplaced_sources_are_refused_by_path() {
    for path in [
        "capabilities.d/README.md",
        "capabilities.d/nested/A.toml",
        "capabilities.d",
    ] {
        let message = refusals(&[(path, "")]);
        assert!(message.starts_with(&format!("{path}:")), "{message}");
    }
    let message = refusals(&[("capabilities.d/A.toml", "[\"open\n")]);
    assert!(message.starts_with("capabilities.d/A.toml:"), "{message}");
}

struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        repo.git(&["init", "-q"]);
        repo.write("docs/guide.md", "Guide\n");
        repo.write("capabilities.d/A.toml", &table("one", "docs/guide.md"));
        repo.commit("Base");
        repo
    }

    fn git(&self, args: &[&str]) {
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
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.0.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }

    fn check(&self, extra: &[&str]) -> (Option<i32>, String) {
        let Output { status, stdout, .. } = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
            .args(["--check-changelog-docs", "--base", "HEAD~1", "--cwd"])
            .arg(self.0.path())
            .args(extra)
            .output()
            .unwrap();
        (status.code(), String::from_utf8(stdout).unwrap())
    }
}

#[test]
fn the_gate_accepts_a_returning_legacy_table_and_names_its_fragment() {
    let repo = Repo::new();
    repo.write("capabilities.toml", &table("two", "docs/guide.md"));
    repo.write("changelog.d/NEW-ITEM.md", "- Declared two.\n");
    repo.commit("Declare two\n\nPlan-Item: plangraph:NEW-ITEM");
    let (code, stdout) = repo.check(&[]);
    assert_eq!(code, Some(0), "{stdout}");
    assert!(
        stdout.contains("move `two` to capabilities.d/NEW-ITEM.toml and delete capabilities.toml"),
        "{stdout}"
    );
    assert!(!stdout.contains("<ITEM>"), "{stdout}");
}

#[test]
fn the_gate_says_what_to_do_with_an_empty_or_repeating_legacy_file() {
    let repo = Repo::new();
    repo.write("capabilities.toml", "");
    repo.write("changelog.d/NEW-ITEM.md", "- Brought the file back.\n");
    repo.commit("Empty file");
    let (code, stdout) = repo.check(&[]);
    assert_eq!(code, Some(0), "{stdout}");
    assert!(
        stdout.contains("capabilities.toml declares nothing: delete it"),
        "{stdout}"
    );
    repo.write("capabilities.toml", &table("one", "docs/guide.md"));
    repo.commit("Repeat one");
    let (code, stdout) = repo.check(&[]);
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.contains("delete it from capabilities.toml"),
        "{stdout}"
    );
    assert!(stdout.contains("move its new tables to"), "{stdout}");
}

#[test]
fn the_gate_asks_for_the_item_when_no_commit_names_one() {
    let repo = Repo::new();
    repo.write("capabilities.toml", &table("two", "docs/guide.md"));
    repo.write("changelog.d/NEW-ITEM.md", "- Declared two.\n");
    repo.commit("Declare two");
    let (code, stdout) = repo.check(&[]);
    assert_eq!(code, Some(0), "{stdout}");
    assert!(stdout.contains("capabilities.d/<ITEM>.toml"), "{stdout}");
}

#[test]
fn the_gate_refuses_a_committed_duplicate_and_only_warns_when_asked() {
    let repo = Repo::new();
    repo.write("capabilities.d/B.toml", &table("one", "docs/guide.md"));
    repo.write("changelog.d/B.md", "- Declared one again.\n");
    repo.commit("Declare one again");
    let (code, stdout) = repo.check(&[]);
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.contains("FAIL: capabilities.d/A.toml and capabilities.d/B.toml both declare `one`"),
        "{stdout}"
    );
    assert!(stdout.contains("check-changelog-docs: FAIL"), "{stdout}");
    let (code, stdout) = repo.check(&["--warn-only"]);
    assert_eq!(code, Some(0), "{stdout}");
    assert!(
        stdout.contains("warning: capabilities.d/A.toml"),
        "{stdout}"
    );
}
