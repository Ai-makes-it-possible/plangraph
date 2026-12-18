use super::*;
use crate::land::build_tests::g;

/// A landed range files one item for each missing doc and finds newly stale citations.
#[test]
fn docs_audit_names_commits_and_files_each_gap_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    g(root, &["init", "-qb", "main"]);
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        ".docs-map",
        "rust/a.rs -> docs/A.md\nrust/b.rs -> docs/B.md\n",
    );
    write("rust/a.rs", "pub fn removed() {}\n");
    write("rust/b.rs", "pub fn kept() {}\n");
    write("rust/deleted.rs", "pub fn gone() {}\n");
    write(
        "docs/A.md",
        "See `rust/a.rs::removed` and `rust/deleted.rs`.\n",
    );
    write("docs/B.md", "Reference\n");
    g(root, &["add", "-A"]);
    g(root, &["commit", "-qm", "base"]);
    let base = g(root, &["rev-parse", "HEAD"]);
    write("rust/a.rs", "pub fn replacement() {}\n");
    write("rust/b.rs", "pub fn kept() { let _x = 1; }\n");
    g(root, &["rm", "rust/deleted.rs"]);
    g(
        root,
        &["commit", "-qam", "feature\n\nChangelog: skip (fixture)"],
    );
    let head = g(root, &["rev-parse", "HEAD"]);

    let report = changelog_docs::check(root, &base, &head, None).unwrap();
    let definitions = definitions(root, &base, &head, &report.missing_docs).unwrap();
    assert_eq!(definitions.len(), 2);
    assert!(definitions
        .values()
        .all(|definition| definition["description"].as_str().unwrap().contains(&head)));
    let mut keeper = KeeperFixture::default();
    let delivered = file_gaps(&mut keeper, definitions.clone());
    assert!(delivered.refused.is_empty());
    let retried = file_gaps(&mut keeper, definitions);
    assert!(retried.refused.is_empty());
    assert_eq!(retried.filed, delivered.filed);
    assert_eq!(keeper.items.len(), 2);
    let stale = stale_citations(root, &base, &head).unwrap();
    assert_eq!(
        stale,
        [
            "docs/A.md:1: stale reference to rust/a.rs::removed",
            "docs/A.md:1: stale reference to rust/deleted.rs",
        ]
    );
}

const CAP: usize = 2000;

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    g(dir.path(), &["init", "-qb", "main"]);
    dir
}

fn commit(root: &Path) -> String {
    g(root, &["add", "-A"]);
    g(root, &["commit", "-qm", "fixture"]);
    g(root, &["rev-parse", "HEAD"])
}

#[test]
fn fix2_stale_citations_use_the_document_and_line_for_every_match() {
    let dir = fixture();
    let root = dir.path();
    std::fs::write(root.join("removed-a.rs"), "old").unwrap();
    std::fs::write(root.join("removed-b.rs"), "old").unwrap();
    std::fs::write(
        root.join("first.md"),
        "See `removed-a.rs`.\n\nSee `removed-b.rs`.\n",
    )
    .unwrap();
    let second = if cfg!(windows) {
        "second.md"
    } else {
        "second\nfile.md"
    };
    std::fs::write(root.join(second), "Only here.\nSee `removed-a.rs`.\n").unwrap();
    let base = commit(root);
    g(root, &["rm", "removed-a.rs", "removed-b.rs"]);
    let head = commit(root);
    assert_eq!(
        stale_citations(root, &base, &head).unwrap(),
        [
            "first.md:1: stale reference to removed-a.rs",
            "first.md:3: stale reference to removed-b.rs",
            &format!("{second}:2: stale reference to removed-a.rs"),
        ]
    );
}

#[derive(Default)]
struct KeeperFixture {
    items: BTreeMap<String, Value>,
    refused: BTreeSet<String>,
}

impl SliceKeeper for KeeperFixture {
    fn show(&mut self, key: &str) -> Result<Option<Value>, String> {
        Ok(self.items.get(key).cloned())
    }

    fn create_items(&mut self, items: Vec<Value>) -> Result<(), String> {
        for item in items {
            let key = format!("plangraph:{}", item["id"].as_str().unwrap());
            if self.refused.contains(&key)
                || item["description"].as_str().unwrap().chars().count() > CAP
            {
                return Err("fixture refused definition".into());
            }
            assert!(self.items.insert(key, item).is_none());
        }
        Ok(())
    }

    fn edit_definition(&mut self, _: &str, _: Value) -> Result<(), String> {
        panic!("do not edit an existing definition")
    }
}

fn gap(path: &str) -> MissingDocs {
    MissingDocs {
        path: path.into(),
        source: path.into(),
        docs: vec!["Guide.md".into()],
    }
}

#[test]
fn fix2_long_commit_history_keeps_descriptions_bounded_and_both_gaps_deliverable() {
    let dir = fixture();
    let root = dir.path();
    std::fs::write(root.join("busy.rs"), "original").unwrap();
    let base = commit(root);
    for index in 0..50 {
        std::fs::write(root.join("busy.rs"), index.to_string()).unwrap();
        commit(root);
    }
    std::fs::write(root.join("other.rs"), "one change").unwrap();
    let head = commit(root);
    let defs = definitions(root, &base, &head, &[gap("busy.rs"), gap("other.rs")]).unwrap();
    let busy = defs
        .values()
        .find(|def| def["title"].as_str().unwrap().ends_with("busy.rs"))
        .unwrap();
    let description = busy["description"].as_str().unwrap();
    assert!(description.chars().count() <= CAP);
    for value in [&base, &head, "busy.rs", "Guide.md", "additional commit"] {
        assert!(description.contains(value), "{description}");
    }
    let mut keeper = KeeperFixture::default();
    let delivery = file_gaps(&mut keeper, defs);
    assert!(delivery.refused.is_empty());
    assert_eq!(delivery.filed.len(), 2);
    assert_eq!(keeper.items.len(), 2);
}

#[test]
fn fix2_keeper_refusal_does_not_prevent_delivery_of_later_gaps() {
    let definitions = BTreeMap::from([
        (
            "plangraph:A".into(),
            json!({"id": "A", "description": "first"}),
        ),
        (
            "plangraph:B".into(),
            json!({"id": "B", "description": "later"}),
        ),
    ]);
    let mut keeper = KeeperFixture {
        refused: BTreeSet::from(["plangraph:A".into()]),
        ..Default::default()
    };
    let result = file_gaps(&mut keeper, definitions);
    assert_eq!(result.filed, ["plangraph:B"]);
    assert_eq!(result.refused, ["plangraph:A: fixture refused definition"]);
    assert!(keeper.items.contains_key("plangraph:B"));
}

#[test]
fn fix2_stale_citations_accept_nul_terminated_text_records() {
    let removed = BTreeSet::from(["a.rs".into(), "b.rs".into()]);
    let output = concat!(
        "rev:first.md\0",
        "1\0See `a.rs`.\0",
        "rev:second.md\0",
        "4\0See `b.rs`.\0"
    );
    assert_eq!(
        grep_citations(output, "rev", &removed).unwrap(),
        [
            "first.md:1: stale reference to a.rs",
            "second.md:4: stale reference to b.rs",
        ]
    );
}
