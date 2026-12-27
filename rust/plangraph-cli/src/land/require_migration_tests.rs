use super::build_tests::Fx;
use super::keeper_schema_tests::{commit, python, registry};
use super::require_migration::*;
use std::collections::BTreeMap;

/// A native migration rise reaches the PR-body gate even when the startup minimum stays put.
#[test]
fn latest_native_schema_requires_its_migration_line() {
    use super::build_tests::g;
    use super::keeper_schema::{at, rise};

    let fx = Fx::new();
    let repo = fx.path();
    let registry = commit(&fx, Some(&registry(1..=29)));
    g(repo, &["checkout", "-q", "--detach", &registry]);
    let path = crate::keeper_deployment_schema::PATH;
    std::fs::create_dir_all(repo.join(path).parent().unwrap()).unwrap();
    let revision = |extra: &str| {
        std::fs::write(
            repo.join(path),
            format!("pub const VERSION: u32 = 30;\n{extra}"),
        )
        .unwrap();
        g(repo, &["add", path]);
        g(repo, &["commit", "-qm", "native schema"]);
        g(repo, &["rev-parse", "HEAD"])
    };
    let base = revision("");
    let indented = revision("    pub const LATEST: u32 = 99;\n");
    let head = revision("pub const LATEST: u32 = 31;\n");
    assert_eq!(at(repo, &base, &python), Ok(30));
    assert_eq!(at(repo, &indented, &python), Ok(30));
    assert_eq!(rise(repo, &base, &head, &python), Ok(Some(31)));
    assert!(refused(&fx, &base, &head, "")
        .unwrap_err()
        .contains("needs one line `MIGRATION 31`"));
    assert!(refused(&fx, &base, &head, "MIGRATION 31").is_ok());
    let invalid = revision("pub const LATEST: u32 = invalid;\n");
    assert!(at(repo, &invalid, &python)
        .unwrap_err()
        .contains("unreadable"));
}

fn refused(fx: &Fx, base: &str, head: &str, body: &str) -> Result<String, String> {
    check(fx.path(), base, head, body, &python)
}

#[test]
fn a_schema_rise_is_refused_without_its_migration_line_and_accepted_with_it() {
    let fx = Fx::new();
    let base = commit(&fx, Some(&registry(1..=2)));
    let head = commit(&fx, Some(&registry(1..=3)));
    let err = refused(&fx, &base, &head, "a train\n\nGO-KEYS [a]\n").unwrap_err();
    assert!(
        err.contains("MIGRATION 3") && err.contains("keeper-restart"),
        "{err}"
    );
    for wrong in [
        "MIGRATION 2",
        "MIGRATION +3",
        "MIGRATION  3",
        "MIGRATION 03",
        "note MIGRATION 3 note",
    ] {
        assert!(
            refused(&fx, &base, &head, &format!("x\n{wrong}\n")).is_err(),
            "{wrong}"
        );
    }
    let twice = "MIGRATION 3\nMIGRATION 3\n";
    assert!(refused(&fx, &base, &head, twice).is_err());
    assert!(refused(&fx, &base, &head, "x\nMIGRATION 3\ny\n").is_ok());
    assert!(refused(&fx, &base, &head, "x\r\nMIGRATION 3\r\n").is_ok());
}

#[test]
fn no_rise_needs_no_line_and_a_bad_revision_is_refused() {
    let fx = Fx::new();
    let source = registry(1..=2);
    let two = commit(&fx, Some(&source));
    let same = commit(&fx, Some(&format!("# again\n{source}")));
    assert!(refused(&fx, &two, &same, "no field here").is_ok());
    assert!(refused(&fx, &two, &"0".repeat(40), "MIGRATION 3").is_err());
    assert!(refused(&fx, &two, &same, "MIGRATION 3").is_ok());
}

#[test]
fn the_command_reads_the_body_file() {
    let fx = Fx::new();
    let base = commit(&fx, Some(&registry(1..=2)));
    let head = commit(&fx, Some(&registry(1..=3)));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("body.md");
    let flags = |body: &str| {
        std::fs::write(&file, body).unwrap();
        BTreeMap::from([
            ("repo".to_string(), fx.path().display().to_string()),
            ("base".to_string(), base.clone()),
            ("head".to_string(), head.clone()),
            ("body-file".to_string(), file.display().to_string()),
        ])
    };
    assert!(run_cli(&flags("nothing\n"), &python).is_err());
    assert!(run_cli(&flags("MIGRATION 3\n"), &python).is_ok());
    let mut missing = flags("x");
    missing.remove("body-file");
    assert!(run_cli(&missing, &python)
        .unwrap_err()
        .contains("missing --body-file"));
}
