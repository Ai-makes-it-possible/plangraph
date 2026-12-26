use super::*;
use serde_json::{json, Value};

/// Refuse a sibling commit before Git's three-dot diff substitutes its merge base.
#[test]
fn refuses_non_ancestor_review_base() {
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
    git(&["commit", "--allow-empty", "-qm", "shared"]);
    let shared = git(&["rev-parse", "HEAD"]);
    git(&["commit", "--allow-empty", "-qm", "wrong base"]);
    let base = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "--detach", &shared]);
    git(&["commit", "--allow-empty", "-qm", "writer head"]);
    let head = git(&["rev-parse", "HEAD"]);
    assert_eq!(
        measure_review_patches(repo.path(), &base, &head, None)
            .err()
            .as_deref(),
        Some("review base is not an ancestor of head")
    );
}

/// The planner accepts 40 scopes and refuses the first scope beyond that limit.
#[test]
fn refuses_review_with_more_than_forty_parts() {
    let files: Vec<_> = (0..41)
        .map(|index| MeasuredPatch {
            paths: vec![format!("src/item-{index}.bin")],
            bytes: b"omitted fixture\n".to_vec(),
            item: None,
            generated: false,
            omitted: true,
        })
        .collect();
    let leg = json!({"tool_mode":"tools"});
    let limits = ReviewLimits::from_policy(&Value::Null, &leg);
    let plan = |files| plan_review_parts("base", "head", files, limits, &leg, "", false, false);
    assert_eq!(plan(&files[..40]).unwrap().manifest.parts.len(), 40);
    assert_eq!(
        plan(&files).err().as_deref(),
        Some("review split exceeds 40 parts")
    );
}
