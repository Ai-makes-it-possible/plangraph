//! Check ref parsing and merge-close lane refusals against a large local checkout.
use super::fixture::run;
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::{json, Value};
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
        let (store, git) = store_with_git(py, repos.clone())?;
        let item = |key: &str| -> PyResult<_> {
            let item = PyDict::new(py);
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
        let run = git.getattr("_run")?.unbind();
        let attempt = AtomicUsize::new(0);
        let prefix = format!("refs/heads/unrelated {main}\n");
        let fail_listing = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let run = run.bind(args.py());
            let command = args.get_item(1)?.extract::<Vec<String>>()?;
            if command.first().is_some_and(|arg| arg == "for-each-ref") {
                match attempt.fetch_add(1, Ordering::Relaxed) {
                    0 => {
                        let output = args.py().import("types")?.call_method0("SimpleNamespace")?;
                        output.setattr("returncode", 0)?;
                        output.setattr("stdout", "refs/heads/unrelated missing-object-id\n")?;
                        return Ok(output.unbind());
                    }
                    1 => {
                        return run
                            .call1((
                                args.get_item(0)?,
                                ["for-each-ref", "--fixture-invalid-option"],
                            ))
                            .map(Bound::unbind);
                    }
                    _ => {
                        let timeout = args
                            .py()
                            .import("subprocess")?
                            .call_method1("TimeoutExpired", (command, 1, prefix.as_bytes()))?;
                        return Err(PyErr::from_value(timeout));
                    }
                }
            }
            run.call(args, kwargs).map(Bound::unbind)
        })?;
        git.setattr("_run", fail_listing)?;
        assert_eq!(lanes("demo:NO-LANE")?, None, "malformed ref listing");
        assert_eq!(lanes("demo:NO-LANE")?, None, "failed ref listing");
        assert_eq!(
            lanes("demo:NO-LANE")?,
            None,
            "timed out after partial output"
        );
        Ok(())
    })
    .unwrap();

    run(
        concat!(
            env!("CARGO_CRATE_NAME"),
            "::keeper_snapshot_cache::lanes::keeper_show_lists_lanes_in_a_large_checkout"
        ),
        |f| {
            f.configure("repos", repos);
            f.start(10.0);
            f.mutate(|store, router| {
                let py = store.py();
                let defn = py.import("keeper_util")?.getattr("defn")?;
                let options = PyDict::new(py);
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

/// Both merge-close lane guards see a matching branch first revealed by their fetch.
pub(crate) fn keeper_merge_close_lists_branches_after_fetch() {
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin");
    fs::create_dir(&origin).unwrap();
    git(&origin, &["init", "--initial-branch=main"]);
    let key = "demo:FETCHED-LANE";
    git(
        &origin,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "Main",
            "-m",
            &format!("Plan-Item: {key}"),
        ],
    );
    let main = git(&origin, &["rev-parse", "HEAD"]);
    git(&origin, &["switch", "-c", "fetched-lane+unknown"]);
    git(&origin, &["commit", "--allow-empty", "-m", "Unmerged work"]);
    let branch = "refs/remotes/origin/fetched-lane+unknown";

    for proof in ["_merged_work_commits", "_merged_open_prs_checked"] {
        let repo = dir.path().join(proof);
        git(
            dir.path(),
            &[
                "clone",
                "--single-branch",
                "--branch",
                "main",
                origin.to_str().unwrap(),
                proof,
            ],
        );
        assert!(git(&repo, &["for-each-ref", branch]).is_empty());
        Python::attach(|py| -> PyResult<()> {
            let (store, _) = store_with_git(py, json!({"demo":{"path":repo,"ref":"origin/main"}}))?;
            let item = PyDict::new(py);
            item.set_item("key", key)?;
            item.set_item("project", "demo")?;
            let cached = store.call_method1("_work", (&item, false))?;
            assert_eq!(
                cached.get_item("lanes")?.extract::<Option<Vec<String>>>()?,
                Some(vec![])
            );
            let env = PyDict::new(py);
            env.set_item("PG_KEEPER_POLICY_BIN", env!("CARGO_BIN_EXE_plangraph"))?;
            let patch = py
                .import("unittest.mock")?
                .getattr("patch")?
                .call_method1("dict", (py.import("os")?.getattr("environ")?, env))?;
            patch.call_method0("start")?;
            let result = if proof == "_merged_work_commits" {
                store.call_method1(proof, (&item,))
            } else {
                store.call_method1(proof, (&item, "D-1", &main, 0))
            };
            patch.call_method0("stop")?;
            assert!(!git(&repo, &["for-each-ref", branch]).is_empty());
            let error = result.unwrap_err();
            assert_eq!(
                error.value(py).getattr("code")?.extract::<String>()?,
                "evidence_unverified",
                "{proof}"
            );
            assert_eq!(
                error.value(py).getattr("msg")?.extract::<String>()?,
                "unmerged_work_or_lanes_unknown",
                "{proof}"
            );
            Ok(())
        })
        .unwrap();
    }
}

/// A branch created after complete-history proof preparation invalidates the manual write.
pub(crate) fn keeper_manual_close_rechecks_lanes_during_write() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "--initial-branch=main"]);
    git(repo, &["commit", "--allow-empty", "-m", "Main"]);
    let main = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["commit", "--allow-empty", "-m", "Unmerged work"]);
    let lane = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["update-ref", "refs/heads/main", &main]);
    let branch = "refs/heads/lane/late-lane";

    Python::attach(|py| -> PyResult<()> {
        let (store, _) = store_with_git(py, json!({"demo":{"path":repo,"ref":"main"}}))?;
        let item = PyDict::new(py);
        item.set_item("key", "demo:LATE-LANE")?;
        item.set_item("project", "demo")?;
        item.set_item("state", "open")?;
        item.set_item("review_tier", "standard")?;
        let pinned = item.copy()?;
        pinned.set_item("_close_head", &main)?;
        let proof = PyDict::new(py);
        proof.set_item("head", &main)?;
        proof.set_item("pr", 1)?;
        let nullcontext = py.import("contextlib")?.getattr("nullcontext")?;
        let mock = py.import("unittest.mock")?.getattr("Mock")?;
        let returns = |name: &str, value: Bound<'_, PyAny>| -> PyResult<()> {
            let kwargs = PyDict::new(py);
            kwargs.set_item("return_value", value)?;
            store.setattr(name, mock.call((), Some(&kwargs))?)
        };
        for name in [
            "_require_role",
            "_assert_unlocked",
            "_ctx",
            "_merged_scan_go_rows",
            "_landing_floor",
            "_live_status",
        ] {
            returns(name, py.None().into_bound(py))?;
        }
        returns("_decisions_snapshot", nullcontext.call0()?)?;
        returns("_get_or_refuse", item.into_any())?;
        returns(
            "_manual_deploy_scan",
            (pinned, py.None(), Vec::<String>::new())
                .into_pyobject(py)?
                .into_any(),
        )?;
        returns(
            "_merged_go_proof",
            (&main, py.None()).into_pyobject(py)?.into_any(),
        )?;
        returns("_named_merge_proof", proof.into_any())?;
        returns(
            "_merged_go_scope_matches",
            true.into_pyobject(py)?.to_owned().into_any(),
        )?;
        returns(
            "_deploy_pending",
            Vec::<String>::new().into_pyobject(py)?.into_any(),
        )?;
        returns(
            "_seats_or_flag",
            (Vec::<String>::new(), Vec::<String>::new(), py.None())
                .into_pyobject(py)?
                .into_any(),
        )?;
        returns(
            "_merged_go_scope",
            (py.None(), py.None()).into_pyobject(py)?.into_any(),
        )?;
        returns("_land_merged", py.None().into_bound(py))?;
        let path = repo.to_owned();
        store.setattr(
            "_write",
            PyCFunction::new_closure(py, None, None, move |args, _| {
                git(&path, &["update-ref", branch, &lane]);
                args.py()
                    .import("contextlib")?
                    .call_method0("nullcontext")
                    .map(Bound::unbind)
            })?,
        )?;
        let caller = py.import("types")?.call_method0("SimpleNamespace")?;
        caller.setattr("name", "router")?;
        let result = store.call_method1(
            "_close_merged",
            (caller, "demo:LATE-LANE", "D-1", py.None(), 0, true, true),
        );
        assert!(!git(repo, &["for-each-ref", branch]).is_empty());
        let error = result.unwrap_err();
        assert_eq!(
            error.value(py).getattr("msg")?.extract::<String>()?,
            "unmerged_work_or_lanes_unknown"
        );
        store
            .getattr("_land_merged")?
            .call_method0("assert_not_called")?;
        Ok(())
    })
    .unwrap();
}

/// Construct the production Store and Git adapter without database dependencies.
fn store_with_git(py: Python<'_>, repos: Value) -> PyResult<(Bound<'_, PyAny>, Bound<'_, PyAny>)> {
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
    let ctx = PyDict::new(py);
    ctx.set_item("git", &git)?;
    let args = PyDict::new(py);
    args.set_item("ctx", ctx)?;
    let store = py
        .import("plangraph.keeper.store")?
        .getattr("Store")?
        .call((py.None(),), Some(&args))?;
    Ok((store, git))
}

/// Run Git in the fixture with an isolated commit identity.
fn git(repo: &Path, args: &[&str]) -> String {
    let out = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
