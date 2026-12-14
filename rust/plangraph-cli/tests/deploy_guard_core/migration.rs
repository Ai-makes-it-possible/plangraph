use super::{fixture_git, merge_calls, test_python, with_batch_landing};

#[path = "../../../test_support/keeper_schema.rs"]
mod keeper_schema;

/// Exercise the migration gate through batch land with a real schema rise and an isolated forge.
#[test]
fn keeper_migration_needs_a_head_bound_go_marker() {
    use std::fs;

    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path();
    let repo = home.join("repo");
    let schema = repo.join("src/plangraph/keeper/schema_pg.py");
    fs::create_dir_all(schema.parent().unwrap()).unwrap();
    fixture_git(&repo, &["init", "-qb", "main"]);
    let commit = |version| {
        fs::write(&schema, keeper_schema::registry(1..=version)).unwrap();
        fixture_git(&repo, &["add", "src"]);
        fixture_git(&repo, &["commit", "-qm", "fixture schema"]);
        fixture_git(&repo, &["rev-parse", "HEAD"])
    };
    let base = commit(1);
    commit(2);
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "plangraph"));
    let path = python
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
        .unwrap();
    with_batch_landing(home, &repo, &base, path, |head, land| {
        let row = home.join("go-row.txt");
        let go = format!("GO example/repo PR #100 GO-HEAD {head}");
        let refuses = |row| {
            let output = land("train-pr-merge", row);
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("must include MIGRATION 2"), "{stderr}");
            assert_eq!(merge_calls(home), 0);
        };
        refuses(None);
        for bad in [
            format!("{go}; MIGRATION 1"),
            format!(
                "GO example/repo PR #100 GO-HEAD {}; MIGRATION 2",
                "f".repeat(40)
            ),
            format!("GO example/repo PR #101 GO-HEAD {head}; MIGRATION 2"),
            format!("NO {go}; MIGRATION 2"),
            format!("{go}\nMIGRATION 2"),
            format!("{go}; MIGRATION 2; MIGRATION 2"),
        ] {
            fs::write(&row, bad).unwrap();
            refuses(Some(&row));
        }
        fs::write(&row, format!("| D-123 | repo | (15:46Z, date -u) GO #100 repo at GO-HEAD {head}; MIGRATION 2 | ROUTER |\n")).unwrap();
        let accepted = land("train-pr-merge", Some(&row));
        assert!(accepted.status.success(), "{accepted:?}");
        assert_eq!(merge_calls(home), 1);
    });
}
