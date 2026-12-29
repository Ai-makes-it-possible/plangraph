//! Check ref parsing and merge-close lane refusals against a large local checkout.
use super::git;
use crate::keeper_snapshot_cache::fixture::run;
use pyo3::{prelude::*, types::PyCFunction};
use serde_json::json;
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

/// Distinguish empty, open and unknown lanes in a 5,001-branch checkout.
pub(crate) fn keeper_show_lists_lanes_in_a_large_checkout() {
    const CASES: [(&str, Option<&[&str]>); 6] = [
        ("demo:NO-LANE", Some(&[])),
        ("demo:HAS-LANE", Some(&["zz/has-lane"])),
        ("demo:INVALID-LANE", None),
        ("demo:CAPPED-LANES", None),
        ("demo:UNICODE-LANE", None),
        ("demo:MERGED-LANE", Some(&[])),
    ];
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "--initial-branch=main"]);
    git(
        repo,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "Main",
            "-m",
            "Plan-Item: demo:MERGED-LANE",
        ],
    );
    let main = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["commit", "--allow-empty", "-m", "Lane"]);
    let lane = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["update-ref", "refs/heads/main", &main]);
    let mut refs: String = (0..4_991)
        .map(|n| format!("{main} refs/heads/filler/{n:04}\n"))
        .collect();
    for n in 0..5 {
        refs.push_str(&format!("{lane} refs/heads/aa/capped-lanes/{n}\n"));
    }
    refs.push_str(&format!("{lane} refs/heads/zz/has-lane\n"));
    refs.push_str(&format!("{lane} refs/heads/zz/invalid-lane+capped-lanes\n"));
    refs.push_str(&format!("{lane} refs/heads/zz/prefix\u{a0}unicode-lane\n"));
    refs.push_str(&format!("{main} refs/heads/zz/prefix+merged-lane\n"));
    fs::write(repo.join(".git/packed-refs"), refs).unwrap();
    assert_eq!(
        git(repo, &["for-each-ref", "refs/heads"]).lines().count(),
        5_001
    );

    let repos = json!({"demo":{"path":repo,"ref":"refs/heads/main"}});
    // The production store's lane lookup only needs Git, so exercise it even without PostgreSQL.
    Python::attach(|py| -> PyResult<()> {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
        py.import("sys")?
            .getattr("path")?
            .call_method1("insert", (0, source.to_str().unwrap()))?;
        let repos = py
            .import("json")?
            .call_method1("loads", (repos.to_string(),))?;
        let git = py
            .import("plangraph.keeper.evidence_git")?
            .call_method1("GitAdapter", (repos,))?;
        let ctx = pyo3::types::PyDict::new(py);
        ctx.set_item("git", &git)?;
        let args = pyo3::types::PyDict::new(py);
        args.set_item("ctx", ctx)?;
        let store = py
            .import("plangraph.keeper.store")?
            .getattr("Store")?
            .call((py.None(),), Some(&args))?;
        let item = |key: &str| -> PyResult<_> {
            let item = pyo3::types::PyDict::new(py);
            item.set_item("key", key)?;
            item.set_item("project", "demo")?;
            item.set_item("_close_head", &main)?;
            Ok(item)
        };
        let lanes = |key: &str| -> PyResult<Option<Vec<String>>> {
            let work = store.call_method1("_work", (item(key)?, false, true))?;
            work.get_item("lanes")?.extract()
        };
        for (key, expected) in CASES {
            assert_eq!(
                lanes(key)?,
                expected.map(|names| names.iter().map(ToString::to_string).collect()),
                "{key}"
            );
        }
        for key in ["demo:INVALID-LANE", "demo:UNICODE-LANE"] {
            let invalid = item(key)?;
            let refusals = [
                store.call_method1("_merged_work_commits", (&invalid,)),
                store.call_method1("_merged_open_prs_checked", (&invalid, "D-1", &main, 0)),
            ];
            for refusal in refusals {
                let error = refusal.unwrap_err();
                assert_eq!(
                    error.value(py).getattr("code")?.extract::<String>()?,
                    "evidence_unverified"
                );
                assert_eq!(
                    error.value(py).getattr("msg")?.extract::<String>()?,
                    "unmerged_work_or_lanes_unknown"
                );
            }
        }
        let merged = item("demo:MERGED-LANE")?;
        assert_eq!(
            store
                .call_method1("_merged_work_commits", (&merged,))?
                .len()?,
            1
        );
        let result = store.call_method1("_merged_open_prs_checked", (&merged, "D-1", &main, 0));
        let error = result.unwrap_err();
        assert_eq!(
            error.value(py).getattr("msg")?.extract::<String>()?,
            "merged_pr_head_missing"
        );

        let run = git.getattr("_run")?.unbind();
        let attempt = AtomicUsize::new(0);
        let fail_listing = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let run = run.bind(args.py());
            let command = args.get_item(1)?.extract::<Vec<String>>()?;
            if command.first().is_some_and(|arg| arg == "for-each-ref") {
                if attempt.fetch_add(1, Ordering::Relaxed) == 0 {
                    let output = args.py().import("types")?.call_method0("SimpleNamespace")?;
                    output.setattr("returncode", 0)?;
                    output.setattr("stdout", "missing-object-id refs/heads/unrelated\n")?;
                    return Ok(output.unbind());
                }
                return run
                    .call1((
                        args.get_item(0)?,
                        ["for-each-ref", "--fixture-invalid-option"],
                    ))
                    .map(Bound::unbind);
            }
            run.call(args, kwargs).map(Bound::unbind)
        })?;
        git.setattr("_run", fail_listing)?;
        assert_eq!(lanes("demo:NO-LANE")?, None, "malformed ref listing");
        assert_eq!(lanes("demo:NO-LANE")?, None, "failed ref listing");
        Ok(())
    })
    .unwrap();

    run(
        concat!(
            env!("CARGO_CRATE_NAME"),
            "::keeper_snapshot_cache::read_origin::keeper_show_lists_lanes_in_a_large_checkout"
        ),
        |f| {
            f.configure("repos", repos);
            f.start(10.0);
            f.mutate(|store, router| {
                let py = store.py();
                let defn = py.import("keeper_util")?.getattr("defn")?;
                let options = pyo3::types::PyDict::new(py);
                options.set_item("kind", "goal")?;
                let children = CASES.map(|(key, _)| key.split_once(':').unwrap().1);
                let mut items = children
                    .into_iter()
                    .map(|key| defn.call1((key,)))
                    .collect::<PyResult<Vec<_>>>()?;
                let goal = defn.call(("GOAL", children), Some(&options))?;
                items.push(goal);
                store.call_method1("create_items", (router, items))?;
                Ok(())
            });
            for (key, lanes) in CASES {
                let reply = f.get(&format!("show/{key}?fmt=json"), "reader");
                assert_eq!(reply.status, 200, "{key}: {}", reply.json());
                assert_eq!(reply.json()["work_exists"]["lanes"], json!(lanes), "{key}");
            }
        },
    );
}
