mod benchmark;

use super::*;

/// Exercise the ready callback when candidates change or ranking advances the ref.
#[cfg(test)]
pub(in super::super) fn check_ready_races(py: &Python, namespace: &Object<'_>) -> Result<()> {
    use super::super::super::batch::{invoke, method};
    use pg_worker_core::git_test_support;

    let missing = crate::spec::prerequisite_git::bind(
        "demo:MISSING",
        Some("docs/specs/MISSING.md"),
        &Policy::Absent,
    );
    for (policy, code) in [
        (Policy::Legacy, "legacy_classification_needed"),
        (missing, "needs_spec"),
        (Policy::Unverified, "unverified_packet"),
        (Policy::Unavailable, "spec_preflight_unavailable"),
    ] {
        assert_eq!(policy.notice(), Some(code));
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
    git(&["commit", "--allow-empty", "-qm", "base"]);
    held_packet(root.path())?;
    git(&["add", "docs"]);
    git(&["commit", "-qm", "hold"]);
    let first = git(&["rev-parse", "HEAD"]);
    git(&["rm", "-q", "docs/specs/LANE.card.yaml"]);
    git(&["commit", "-qm", "incomplete packet"]);
    let second = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/heads/main", &first]);

    let builtins = py.module("builtins")?;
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

    let run = |registered: bool,
               advance_ref: bool,
               rankings: &[Value]|
     -> Result<std::result::Result<Value, String>> {
        let adapter = py.dict()?;
        adapter.method(
            "__setitem__",
            &[&py.text("git")?, if registered { &git } else { &none }],
        )?;
        let conn = fixture_graph(py)?;
        if registered {
            conn.method(
                "execute",
                &[&py.text("INSERT INTO items VALUES ('demo:LANE','demo','open','lane',NULL)")?],
            )?;
        }
        let store = namespace.call(&[], &[("_adapter", &adapter.attr("get")?), ("conn", &conn)])?;
        let update = advance_ref.then(|| {
            let path = root.path().join(".git/refs/heads/main");
            std::fs::write(&path, format!("{first}\n")).unwrap();
            (path, &second)
        });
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
    let absent = json!({"items":[row],"spec_blocked":[],"spec_notices":[{"key":"demo:LANE","code":"needs_spec"}]});
    assert_eq!(late, absent);
    let moved = run(true, true, std::slice::from_ref(&initial))?.unwrap();
    let held = json!([{"key":"demo:LANE","reasons":[{"code":"held_at_dispatch"}]}]);
    assert_eq!(
        moved,
        json!({"items":[],"spec_blocked":held,"spec_notices":[]})
    );
    assert_eq!(
        run(true, false, std::slice::from_ref(&initial))?.unwrap(),
        absent
    );

    let mut additional = row.clone();
    additional["key"] = json!("demo:ANOTHER");
    let both = json!({"items":[row,additional]});
    let retried = run(true, true, &[both.clone(), both.clone()])?.unwrap();
    assert_eq!(retried["spec_blocked"], held);
    assert_eq!(retried["items"], json!([additional]));
    assert_eq!(
        retried["spec_notices"],
        json!([{"key":"demo:ANOTHER","code":"needs_spec"}])
    );
    let null_kind = json!({"key":"demo:LANE","kind":null});
    let null_rank = json!({"items":[null_kind]});
    assert_eq!(
        run(true, true, &[null_rank])?.unwrap(),
        json!({"items":[null_kind],"spec_blocked":[],"spec_notices":[]})
    );

    let unavailable = json!({"items":[row],"spec_blocked":[],"spec_notices":[{"key":"demo:LANE","code":"spec_preflight_unavailable"}]});
    let stale = py.arguments(&[
        &clock,
        &py.json(&json!({"ref":"refs/heads/main","origin_stale":true}))?,
    ])?;
    cache.method("__setitem__", &[&cache_key, &stale])?;
    assert_eq!(
        run(true, false, std::slice::from_ref(&initial))?.unwrap(),
        unavailable
    );
    let conflict = run(false, false, &[initial, both])?;
    assert_eq!(
        conflict,
        Err("conflict: ready candidates changed during spec preflight; retry ready".into())
    );
    Ok(())
}

/// Author a digest-correct held packet before the fixture moves the ref.
fn held_packet(root: &std::path::Path) -> Result<()> {
    use crate::runner::download::sha256_bytes;
    let binary = std::env::var_os("PG_KEEPER_POLICY_BIN").ok_or("missing fixture policy binary")?;
    let plan = "items: [{id: LANE, title: Fixture, evidence_after_deploy: fixture, files: [src/lib.rs], checks: [{test: 'cargo target fixture::sample', entry: src/lib.rs, result: Sample, command: sample}]}]\n";
    std::fs::write(root.join("plan.yaml"), plan).unwrap();
    let mut command = std::process::Command::new(binary);
    pg_worker_core::git_test_support::configure(&mut command, root);
    let output = command
        .env("PLANGRAPH_ENV_FILE", root.join("fixture.env"))
        .args(["spec", "start", "demo:LANE", ".", "plan.yaml"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let card_path = root.join("docs/specs/LANE.card.yaml");
    let prose_path = root.join("docs/specs/LANE.md");
    let original = std::fs::read(&card_path).unwrap();
    let mut card: Value = serde_json::from_slice(&original).unwrap();
    card["prerequisites"][0]["value"] = json!(true);
    let card = card.to_string();
    let prose = std::fs::read_to_string(&prose_path)
        .unwrap()
        .replace("Held at dispatch false", "Held at dispatch true")
        .replace(&sha256_bytes(&original), &sha256_bytes(card.as_bytes()));
    std::fs::write(card_path, card).unwrap();
    std::fs::write(prose_path, prose).unwrap();
    Ok(())
}

/// An observed typed prerequisite still blocks an otherwise eligible lane.
fn check_verified_dependency(py: &Python) -> Result<()> {
    use crate::spec::prerequisites::Prerequisites;

    let class = py.module("plangraph.keeper.store")?.attr("Store")?;
    let store = class.attr("__new__")?.call(&[&class], &[])?;
    store.set("resolve_key", &py.module("builtins")?.attr("str")?)?;
    let req = Prerequisites {
        items: BTreeSet::from(["demo:DEP".into()]),
        ..Default::default()
    };
    let reasons = reasons(
        py,
        &store,
        "demo",
        &[json!("demo:DEP")],
        "demo:LANE",
        req,
        Some(&BTreeMap::from([("demo:DEP".into(), "open".into())])),
    )?;
    assert_eq!(
        reasons,
        [json!({"code":"unmet_prerequisite","prerequisite":"demo:DEP","state":"open"})]
    );
    Ok(())
}

/// Use a disposable relational projection with the same cursor shape as Keeper.
fn fixture_graph(py: &Python) -> Result<Object<'_>> {
    let conn = py
        .module("sqlite3")?
        .method("connect", &[&py.text(":memory:")?])?;
    conn.method("execute", &[&py.text(
        "CREATE TABLE items(key TEXT PRIMARY KEY, project TEXT, state TEXT, kind TEXT, owner TEXT)"
    )?])?;
    Ok(conn)
}
