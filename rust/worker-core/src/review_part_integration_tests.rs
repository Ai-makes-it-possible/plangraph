use super::*;

#[test]
fn expired_integration_budget_does_not_start_another_lookup() {
    let mut git = Command::new("git");
    git.arg("--version");
    assert!(bounded(&mut git, Instant::now()).is_none());
}

#[test]
fn integration_reports_cross_part_and_unchanged_callers_without_an_index() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = crate::git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    let put = |file, text| std::fs::write(repo.path().join(file), text).unwrap();
    put("api.rs", "pub fn count() -> u8 { 1 }\n");
    put("caller.rs", "fn caller() { let _ = count(); }\n");
    put("unchanged.rs", "fn unchanged() { let _ = count(); }\n");
    git(&["add", "."]);
    git(&["commit", "-qm", "original callers"]);
    let base = git(&["rev-parse", "HEAD"]);
    put("api.rs", "pub fn count() -> u16 { 1 }\n");
    put("caller.rs", "fn caller() { let value = count(); }\n");
    git(&["commit", "-qam", "change the signature"]);
    let head = git(&["rev-parse", "HEAD"]);
    let files = super::super::measure_review_patches(repo.path(), &base, &head, None).unwrap();
    let limits = super::super::ReviewLimits {
        max_changed_lines: 400,
        max_files: 1,
        max_patch_bytes: super::super::DEFAULT_DIFF_CAP,
        max_attempts_per_part: 3,
    };
    let make_plan = || {
        super::super::plan_review_parts(
            &base,
            &head,
            &files,
            limits,
            &Value::Null,
            "",
            false,
            false,
        )
        .unwrap()
    };
    let mut plan = make_plan();
    assert_eq!(plan.manifest.parts.len(), 2);
    add_integration_parts(
        &mut plan,
        repo.path(),
        &files,
        "Maintain the caller contract",
        None,
    );
    assert_eq!(plan.manifest.parts.len(), 3);
    let evidence = std::str::from_utf8(&plan.patches[2]).unwrap();
    assert!(
        evidence.contains("caller.rs:1") && evidence.contains("unchanged.rs:1"),
        "{evidence}"
    );
    assert!(evidence.contains("Text-search") && evidence.contains("Maintain the caller contract"));

    let mut scoped = make_plan();
    add_integration_parts(
        &mut scoped,
        repo.path(),
        &files,
        "Maintain the caller contract",
        Some(&["api.rs".into(), "caller.rs".into()]),
    );
    assert_eq!(scoped.manifest.parts[2].paths, ["api.rs", "caller.rs"]);
    let evidence = std::str::from_utf8(&scoped.patches[2]).unwrap();
    assert!(
        evidence.contains("caller.rs:1") && !evidence.contains("unchanged.rs"),
        "{evidence}"
    );
}

/// Chunk a long list of review edges without dropping any of the readers.
#[test]
fn many_readers_of_one_contract_stay_in_the_integration_scopes() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = crate::git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    let put = |file, text: &str| std::fs::write(repo.path().join(file), text).unwrap();
    put("api.rs", "pub fn count() -> u8 { 1 }\n");
    put("notes.rs", "// before\n");
    put("readers.rs", &"fn reader() { count(); }\n".repeat(400));
    git(&["add", "."]);
    git(&["commit", "-qm", "many readers"]);
    let base = git(&["rev-parse", "HEAD"]);
    put("api.rs", "pub fn count() -> u16 { 1 }\n");
    put("notes.rs", "// after\n");
    git(&["commit", "-qam", "change the signature"]);
    let head = git(&["rev-parse", "HEAD"]);
    let files = super::super::measure_review_patches(repo.path(), &base, &head, None).unwrap();
    let limits = super::super::ReviewLimits {
        max_changed_lines: 400,
        max_files: 1,
        max_patch_bytes: super::super::DEFAULT_DIFF_CAP,
        max_attempts_per_part: 3,
    };
    let mut plan = super::super::plan_review_parts(
        &base,
        &head,
        &files,
        limits,
        &Value::Null,
        "",
        false,
        false,
    )
    .unwrap();
    add_integration_parts(&mut plan, repo.path(), &files, "criteria", None);
    assert_eq!(plan.manifest.parts.len(), 5);
    let lines: BTreeSet<_> = plan
        .integration
        .values()
        .flatten()
        .map(|edge| {
            assert_eq!(edge.contract, "api.rs");
            assert_eq!(edge.symbol, "count");
            assert_eq!(edge.reader.as_deref(), Some("readers.rs"));
            edge.line.unwrap()
        })
        .collect();
    assert_eq!(lines, (1..=400).collect());
}
