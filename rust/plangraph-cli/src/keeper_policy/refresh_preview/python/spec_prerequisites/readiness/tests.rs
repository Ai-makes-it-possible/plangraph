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
    git(&["commit", "--allow-empty", "-qm", "first"]);
    let first = git(&["rev-parse", "HEAD"]);
    git(&["commit", "--allow-empty", "-qm", "second"]);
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
            json!({"items":[row],"spec_blocked":[],"spec_notices":[{"key":"demo:LANE","code":"needs_spec"}]}),
            json!({"items":[row],"spec_blocked":[],"spec_notices":[{"key":"demo:LANE","code":"needs_spec"}]})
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

/// Compare the original grouping method and the installed callback on the same 6,000 rows.
#[test]
fn benchmark_ready_packet_projection() {
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
    let Some(output) = std::env::var_os("PLANGRAPH_TEST_READY_BENCH_OUTPUT") else {
        return;
    };
    let Some(py) = interpreter_with(module_path!(), "benchmark_ready_packet_projection", |_| {})
    else {
        return;
    };
    std::fs::write(output, run_benchmark(&py).unwrap()).unwrap();
}

/// Use the original groups and a fixed ranking over a populated SQL projection.
fn run_benchmark(py: &Python) -> Result<String> {
    use crate::keeper_policy::refresh_preview::python::batch::invoke;
    const ITEMS: usize = 6_000;
    const READY: usize = 425;
    const SAMPLES: usize = 9;

    /// Rebuild the fixture ranking from the same 6,000 source rows for each call.
    unsafe extern "C" fn fixture_rank(payload: Raw, args: Raw, _kwargs: Raw) -> Raw {
        invoke(payload, args, |py, payload, _| {
            let graph = py.module("copy")?.method("deepcopy", &[&payload])?;
            let slice = py
                .module("builtins")?
                .method("slice", &[&py.int(READY as _)?])?;
            Ok(Some(graph.method("__getitem__", &[&slice])?))
        })
    }
    static RANK: MethodDef = kw_method(c"fixture_ready_rank", fixture_rank);
    let conn = fixture_graph(py)?;
    let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .map_err(|err| err.to_string())?;
    let fixture = tempfile::tempdir().map_err(|err| err.to_string())?;
    let repo = fixture.path().join("specs");
    let cloned = pg_worker_core::git_test_support::command(fixture.path())
        .args(["clone", "--shared", "--no-checkout", "--quiet"])
        .arg(checkout)
        .arg(&repo)
        .output()
        .map_err(|err| err.to_string())?;
    assert!(
        cloned.status.success(),
        "{}",
        String::from_utf8_lossy(&cloned.stderr)
    );
    let listed = pg_worker_core::git_test_support::command(&repo)
        .args(["ls-tree", "--name-only", "HEAD:docs/specs"])
        .output()
        .map_err(|err| err.to_string())?;
    assert!(
        listed.status.success(),
        "fixture lists specs from the checkout"
    );
    let paths = String::from_utf8(listed.stdout).map_err(|err| err.to_string())?;
    let real_specs: Vec<_> = paths
        .lines()
        .filter_map(|name| name.strip_suffix(".md"))
        .take(324)
        .collect();
    let rows: Vec<_> = (0..ITEMS)
        .map(|index| {
            let (key, project) = real_specs.get(index).map_or_else(
                || (format!("demo:LANE-{index:04}"), "demo"),
                |stem| (format!("plangraph:{stem}"), "plangraph"),
            );
            json!({
                "key": key,
                "state": if index < READY {"open"} else {"done"},
                "project":project, "kind":"lane", "owner":"fixture",
                "depends_on": [], "evidence_kinds": [],
                "description":"Fixture description for a Keeper lane.",
                "title":"Fixture lane", "priority":10, "epoch":1, "round":0,
                "context":{"work_exists":{"commits":[],"prs":[]},"stale":null},
                "ready_status":"ready", "merged_on_default":false
            })
        })
        .collect();
    let params: Vec<_> = rows
        .iter()
        .map(|row| {
            json!([
                row["key"],
                row["project"],
                row["state"],
                row["kind"],
                row["owner"]
            ])
        })
        .collect();
    conn.method(
        "executemany",
        &[
            &py.text("INSERT INTO items VALUES (?,?,?,?,?)")?,
            &py.json(&params)?,
        ],
    )?;
    let adapter = py.dict()?;
    let git = py
        .module("plangraph.keeper.evidence_git")?
        .attr("GitAdapter")?
        .call(
            &[&py.json(&json!({"plangraph":{"path":repo,"ref":"HEAD"}}))?],
            &[],
        )?;
    let cache = py.dict()?;
    let key = py.arguments(&[&py.json(&repo)?, &py.text("HEAD")?])?;
    let cached = py.arguments(&[
        &py.module("time")?.method("monotonic", &[])?,
        &py.json(&json!({"ref":"HEAD","origin_stale":false}))?,
    ])?;
    cache.method("__setitem__", &[&key, &cached])?;
    git.set("_context_work_index", &cache)?;
    adapter.method("__setitem__", &[&py.text("git")?, &git])?;
    let namespace = py.module("types")?.attr("SimpleNamespace")?;
    let graph = py.json(&rows)?;
    let store = namespace.call(
        &[],
        &[
            ("conn", &conn),
            ("_adapter", &adapter.attr("get")?),
            ("_ready_items", &py.scoped_callable(&RANK, &graph)?),
        ],
    )?;
    let original = py
        .module("plangraph.keeper.store_context")?
        .attr("ContextMixin")?
        .attr("_ready_groups")?;
    let signature = py.module("inspect")?.method("signature", &[&original])?;
    let wrapped = py.scoped_callable(&GROUPS, &py.arguments(&[&original, &signature])?)?;
    let args = [
        &store,
        &py.module("builtins")?.attr("None")?,
        &py.module("builtins")?.attr("None")?,
    ];
    let first = original.call(&args, &[])?;
    let second = wrapped.call(&args, &[])?;
    let first_items = lookup(py, &first, "items")?;
    let second_items = lookup(py, &second, "items")?;
    assert_eq!(
        first_items.decode_json::<Vec<Value>>()?,
        second_items.decode_json::<Vec<Value>>()?
    );
    let notices = lookup(py, &second, "spec_notices")?.decode_json::<Vec<Value>>()?;
    assert!(notices
        .iter()
        .any(|notice| notice["code"] == "legacy_classification_needed"));
    assert!(notices.iter().any(|notice| notice["code"] == "needs_spec"));

    let encode = py.module("json")?.attr("dumps")?;
    let mut samples = [[0_u128; 2]; SAMPLES];
    for (index, sample) in samples.iter_mut().enumerate() {
        for arm in [index % 2, 1 - index % 2] {
            let entry = if arm == 0 { &original } else { &wrapped };
            let start = Instant::now();
            encode.call(&[&entry.call(&args, &[])?], &[])?;
            sample[arm] = start.elapsed().as_micros();
        }
    }
    let mut baseline: Vec<_> = samples.iter().map(|sample| sample[0]).collect();
    let mut revised: Vec<_> = samples.iter().map(|sample| sample[1]).collect();
    baseline.sort_unstable();
    revised.sort_unstable();
    Ok(format!(
        "ready fixture items={ITEMS} lanes={READY} packet_stems={} samples={SAMPLES} main_median_us={} revised_median_us={} raw_us={samples:?}\n",
        real_specs.len(), baseline[SAMPLES / 2], revised[SAMPLES / 2]
    ))
}
