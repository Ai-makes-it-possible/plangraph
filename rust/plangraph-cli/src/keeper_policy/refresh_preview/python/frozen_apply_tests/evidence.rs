//! Exercise write-time branch and decision evidence through the native transaction.

use super::{
    configure_reader, expect_refusal, expect_sql, invoke, json, method, MethodDef, Python, Raw,
    Result,
};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use std::path::Path;

static BEGIN: MethodDef = method(c"test_native_close_begin", begin);

/// Refuse a new matching branch created at transaction entry with the default tip unchanged.
#[test]
fn native_write_refuses_branch_created_at_begin() {
    if let Some(py) = interpreter_for(
        module_path!(),
        "native_write_refuses_branch_created_at_begin",
    ) {
        exercise_write_evidence(&py, false).unwrap();
    }
}

/// Refuse a PR-less close if origin cannot confirm a decision present in the warmed scan.
#[test]
fn native_write_refuses_unreadable_origin_decision() {
    if let Some(py) = interpreter_for(
        module_path!(),
        "native_write_refuses_unreadable_origin_decision",
    ) {
        exercise_write_evidence(&py, true).unwrap();
    }
}

/// A successful Git status with a skipped broken branch supplies no lane proof.
#[test]
fn native_lane_listing_is_unknown_for_broken_refs() {
    let Some(py) = interpreter_for(
        module_path!(),
        "native_lane_listing_is_unknown_for_broken_refs",
    ) else {
        return;
    };
    let repo = tempfile::tempdir().unwrap();
    let path = repo.path();
    git(path, &["init", "-qb", "main"]);
    git(path, &["commit", "--allow-empty", "-qm", "delivery"]);
    std::fs::write(path.join(".git/refs/heads/item-a"), "broken\n").unwrap();
    py.bind_delivery_gate().unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&py.json(&json!({"demo": path})).unwrap()])
        .unwrap();
    let sources = py.module("plangraph.keeper.context_sources").unwrap();
    let lanes = sources
        .method(
            "open_lanes",
            &[
                &adapter,
                &py.text("demo").unwrap(),
                &py.text("demo:ITEM-A").unwrap(),
            ],
        )
        .unwrap();
    assert_eq!(lanes.decode_json::<Option<Vec<String>>>().unwrap(), None);
}

/// Run native apply and the real Store proofs, with the database and forge as fixtures.
fn exercise_write_evidence(py: &Python, missing_origin: bool) -> Result<()> {
    let repo = tempfile::tempdir().unwrap();
    let path = repo.path();
    git(path, &["init", "-qb", "main"]);
    git(path, &["commit", "--allow-empty", "-qm", "delivery"]);
    let tip = git(path, &["rev-parse", "HEAD"]);
    git(path, &["switch", "-qc", "side"]);
    git(path, &["commit", "--allow-empty", "-qm", "unmerged"]);
    git(path, &["switch", "-q", "main"]);
    let authority = tempfile::tempdir().unwrap();
    let origin_path = authority.path();
    let decisions_path = origin_path.join("decisions.md");
    let decision = format!("| D-1 | demo | Merge {tip} |\n");
    git(origin_path, &["init", "-qb", "main"]);
    std::fs::write(&decisions_path, &decision).unwrap();
    git(origin_path, &["add", "decisions.md"]);
    git(origin_path, &["commit", "-qm", "Authorize the lane merge"]);

    let types = py.module("types")?;
    let reader = types.method("SimpleNamespace", &[])?;
    let store = types.method("SimpleNamespace", &[])?;
    let server = types.method("SimpleNamespace", &[])?;
    let principal = types.method("SimpleNamespace", &[])?;
    principal.set("name", &py.text("merge-close")?)?;
    let lock = py.module("threading")?.method("RLock", &[])?;
    server.set("store", &store)?;
    server.set("lock", &lock)?;
    reader.set("conn", &types.method("SimpleNamespace", &[])?)?;
    configure_reader(py, &reader, &store, &lock, &tip)?;

    let class = py.module("plangraph.keeper.store")?.attr("Store")?;
    reader.set("_SHA_TOKEN", &class.attr("_SHA_TOKEN")?)?;
    let functools = py.module("functools")?;
    for name in [
        "_adapter",
        "_warm",
        "_merged_auto_proofs",
        "_merged_work_commits",
        "_lane_merge_decision",
        "_decision_snapshot",
    ] {
        reader.set(
            name,
            &functools.method("partial", &[&class.attr(name)?, &reader])?,
        )?;
    }
    let yes = py.json(&true)?;
    let no = py.json(&false)?;
    reader.set("_frozen_lanes", &yes)?;
    reader.set("merge_close_decision", &py.json(&Option::<String>::None)?)?;
    let ctx = py.dict()?;
    let git_adapter = py
        .module("plangraph.keeper.evidence_git")?
        .method("GitAdapter", &[&py.json(&json!({"demo": path}))?])?;
    let decisions = py
        .module("plangraph.keeper.evidence_decisions")?
        .attr("DecisionsAdapter")?
        .call(&[&py.json(&decisions_path)?], &[("from_origin", &yes)])?;
    ctx.method("__setitem__", &[&py.text("git")?, &git_adapter])?;
    ctx.method("__setitem__", &[&py.text("decisions")?, &decisions])?;
    reader.set("ctx", &ctx)?;
    let index = json!({"ref":"main", "target":tip, "prs":{}, "branches":[], "commits":{
        "demo:NEW":[{"sha":tip, "merge":{"subject":"Lane merged under D-1"}}]
    }});
    reader.set("_warmed", &py.json(&json!({"demo":index}))?)?;
    reader.set(
        "_landing_decisions",
        &py.json(&json!({"book":{"rows":{
            "D-1":[decision.trim_end()]
        }}}))?,
    )?;
    let pr = (!missing_origin).then_some(3);
    reader.set(
        "_commit_landing",
        &py.select_page(&py.json(&json!([pr, tip, "2026-12-21T09:00:00Z", tip]))?)?,
    )?;

    let conn = store.attr("conn")?;
    let execute = conn.attr("execute")?;
    if !missing_origin {
        let entry = py.scoped_callable(&BEGIN, &py.json(&path)?)?;
        execute.set("side_effect", &entry)?;
    }
    let stack = py.module("contextlib")?.method("ExitStack", &[])?;
    py.with(&stack, |_| {
        py.merge_reader_hooks(&stack, &server, &reader, Some(&principal))?;
        let item = reader.method("_get_or_refuse", &[&py.text("demo:NEW")?])?;
        let apply = || {
            reader
                .attr("_auto_close_one")?
                .call_preserving_error(&[&principal, &item, &no, &yes, &py.int(0)?], || Ok(()))
        };
        if missing_origin {
            expect_refusal(py, apply()?, "evidence_unverified: merged_pr_missing")?;
            expect_sql(py, &execute, &[])?;
            git(origin_path, &["remote", "add", "origin", "."]);
            let row = apply()?.ok_or_else(|| py.exception_summary().unwrap())?;
            assert_eq!(row.decode_json::<serde_json::Value>()?["state"], "done");
            expect_sql(py, &execute, &["BEGIN IMMEDIATE", "COMMIT"])
        } else {
            expect_refusal(
                py,
                apply()?,
                "evidence_unverified: unmerged_work_or_lanes_unknown",
            )?;
            expect_sql(py, &execute, &["BEGIN IMMEDIATE", "ROLLBACK"])
        }
    })
}

/// Change only the ref listing when the Store begins its write transaction.
unsafe extern "C" fn begin(path: Raw, args: Raw) -> Raw {
    invoke(path, args, |py, path, args| {
        if py.decode(&args.tuple_at(0)?)? == "BEGIN IMMEDIATE" {
            let path: std::path::PathBuf = path.decode_json()?;
            git(&path, &["branch", "lane/new", "side"]);
        }
        py.module("builtins")?.attr("None").map(Some)
    })
}

/// Run Git against a disposable fixture repository.
fn git(path: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(path)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
