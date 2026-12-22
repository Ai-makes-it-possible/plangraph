use super::*;

/// Exercise the ready callback when candidates change or ranking advances the ref.
#[cfg(test)]
pub(in super::super) fn check_ready_races(py: &Python, namespace: &Object<'_>) -> Result<()> {
    use super::super::super::batch::{invoke, method};
    use pg_worker_core::git_test_support;

    let store = namespace.call(&[], &[])?;
    let row = json!({"key":"demo:LEGACY","project":"demo","kind":"lane"});
    for (policy, code) in [
        (Policy::Legacy, "legacy_classification_needed"),
        (Policy::Unavailable, "spec_preflight_unavailable"),
    ] {
        assert_eq!(notice(&policy), Some(code));
        assert!(reasons(py, &store, &row, "demo:LEGACY", policy, &BTreeMap::new())?.is_empty());
    }
    check_verified_dependency(py)?;

    /// Return the ranked projection after applying an optional ref update.
    unsafe extern "C" fn rank(payload: Raw, args: Raw) -> Raw {
        invoke(payload, args, |_, payload, _| {
            let update: Option<(String, String)> = payload.tuple_at(1)?.decode_json()?;
            if let Some((path, commit)) = update {
                std::fs::write(path, format!("{commit}\n")).unwrap();
            }
            Ok(Some(payload.tuple_at(0)?.method("__next__", &[])?))
        })
    }

    static RANK: MethodDef = method(c"fixture_spec_ready_rank", rank);
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = git_test_support::command(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "first"]);
    let first = git(&["rev-parse", "HEAD"]);
    git(&["commit", "--allow-empty", "-qm", "second"]);
    let second = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/heads/main", &first]);

    let builtins = py.module("builtins")?;
    let iterator = py.module("itertools")?;
    let partial = py.module("functools")?.attr("partial")?;
    let mixin = py
        .module("plangraph.keeper.store_context")?
        .attr("ContextMixin")?;
    let signature = py
        .module("inspect")?
        .method("signature", &[&mixin.attr("_ready_groups")?])?;
    let git = py
        .module("plangraph.keeper.evidence_git")?
        .attr("GitAdapter")?
        .call(
            &[&py.json(&json!({"demo": {"path":root.path(),"ref":"refs/heads/main"}}))?],
            &[],
        )?;
    let cache = py.dict()?;
    let cache_key = py.arguments(&[&py.json(&root.path())?, &py.text("refs/heads/main")?])?;
    let clock = py.module("time")?.method("monotonic", &[])?;
    let cached = py.arguments(&[
        &clock,
        &py.json(&json!({"ref":"refs/heads/main","origin_stale":false}))?,
    ])?;
    cache.method("__setitem__", &[&cache_key, &cached])?;
    git.set("_context_work_index", &cache)?;
    let none = builtins.attr("None")?;
    let row = json!({"key":"demo:LANE","project":"demo","state":"open","kind":"lane"});
    let graph = py.json(&json!([row]))?;
    let run = |registered: bool,
               advance_ref: bool,
               rankings: &[Value]|
     -> Result<std::result::Result<Value, String>> {
        let adapter = py.dict()?;
        adapter.method(
            "__setitem__",
            &[&py.text("git")?, if registered { &git } else { &none }],
        )?;
        let head = if registered {
            py.json(&json!([]))?
        } else {
            py.json(&json!([[]]))?
        };
        let rows = iterator.method("chain", &[&head, &iterator.method("repeat", &[&graph])?])?;
        let all_items = partial.call(&[&builtins.attr("next")?, &rows], &[])?;
        let store = namespace.call(
            &[],
            &[
                ("_adapter", &adapter.attr("get")?),
                ("_all_items", &all_items),
            ],
        )?;
        let update = advance_ref.then(|| (root.path().join(".git/refs/heads/main"), &second));
        let ranked = builtins.method("iter", &[&py.json(&rankings)?])?;
        let original = py.scoped_callable(&RANK, &py.arguments(&[&ranked, &py.json(&update)?])?)?;
        let group = py.scoped_callable(&GROUPS, &py.arguments(&[&original, &signature])?)?;
        let result = match group.call_preserving_error(&[&store], || Ok(()))? {
            Some(result) => Ok(result.decode_json()?),
            None => Err(py.exception_summary()?),
        };
        let remaining = builtins.method("next", &[&ranked, &none])?;
        assert_eq!(
            remaining.value, none.value,
            "ready did not rank every supplied view"
        );
        Ok(result)
    };
    let initial = json!({"items":[row]});
    let late = run(false, false, &[initial.clone(), initial.clone()])?.unwrap();
    let moved = run(true, true, std::slice::from_ref(&initial))?.unwrap();
    let unavailable = json!({"items":[row],"spec_blocked":[],"spec_notices":[{"key":"demo:LANE","code":"spec_preflight_unavailable"}]});
    assert_eq!(
        (late, moved),
        (
            json!({"items":[row],"spec_blocked":[],"spec_notices":[]}),
            unavailable.clone()
        )
    );
    let stale = py.arguments(&[
        &clock,
        &py.json(&json!({"ref":"refs/heads/main","origin_stale":true}))?,
    ])?;
    cache.method("__setitem__", &[&cache_key, &stale])?;
    assert_eq!(
        run(true, false, std::slice::from_ref(&initial))?.unwrap(),
        unavailable
    );
    let mut additional = row;
    additional["key"] = json!("demo:ANOTHER");
    let conflict = run(
        false,
        false,
        &[
            initial.clone(),
            json!({"items":[initial["items"][0], additional]}),
        ],
    )?;
    assert_eq!(
        conflict,
        Err("conflict: ready candidates changed during spec preflight; retry ready".into())
    );
    Ok(())
}

/// An observed typed prerequisite still blocks an otherwise eligible lane.
fn check_verified_dependency(py: &Python) -> Result<()> {
    use crate::spec::prerequisites::Prerequisites;

    let class = py.module("plangraph.keeper.store")?.attr("Store")?;
    let store = class.attr("__new__")?.call(&[&class], &[])?;
    store.set("resolve_key", &py.module("builtins")?.attr("str")?)?;
    let row = json!({"key":"demo:LANE","project":"demo","kind":"lane","depends_on":["demo:DEP"]});
    let policy = Policy::Verified(Prerequisites {
        items: BTreeSet::from(["demo:DEP".into()]),
        ..Default::default()
    });
    let reasons = reasons(
        py,
        &store,
        &row,
        "demo:LANE",
        policy,
        &BTreeMap::from([("demo:DEP", "open")]),
    )?;
    assert_eq!(
        reasons,
        [json!({"code":"unmet_prerequisite","prerequisite":"demo:DEP","state":"open"})]
    );
    Ok(())
}
