//! Opt-in comparison of the original and revised ready projection.

use super::*;

/// Compare the original grouping method and the installed callback on the same 6,000 rows.
#[test]
#[ignore = "run explicitly to measure ready projection latency"]
fn benchmark_ready_packet_projection() {
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
    let Some(py) = interpreter_with(
        module_path!(),
        "benchmark_ready_packet_projection",
        |child| {
            child.arg("--ignored");
        },
    ) else {
        return;
    };
    let result = run_benchmark(&py).unwrap();
    if let Some(output) = std::env::var_os("PLANGRAPH_TEST_READY_BENCH_OUTPUT") {
        std::fs::write(output, result).unwrap();
    }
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
