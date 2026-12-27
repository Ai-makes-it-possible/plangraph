//! Measure successive scheduled closes in one native Keeper interpreter.
mod fixture;

use super::{Object, Python, Result};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, time::Instant};

const SAMPLE_FILE: &str = "PG_KEEPER_CLOSE_MEMORY_SAMPLE";

#[test]
/// Drive the scheduled applying verb after one cold pass, with no competing requests.
fn scheduled_close_memory_fixture() {
    let home = tempfile::tempdir().unwrap();
    let output = home.path().join("samples");
    let Some(py) = interpreter_with(module_path!(), "scheduled_close_memory_fixture", |child| {
        pg_worker_core::git_test_support::set_fixture_home(child, home.path());
        child
            .env(SAMPLE_FILE, &output)
            .env_remove("PG_KEEPER_POLICY_BIN")
            .env_remove("PG_LANDING_HOSTS")
            .env_remove("PG_DSN")
            .env_remove("PG_SCHEMA");
    }) else {
        print!("{}", fs::read_to_string(output).unwrap());
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let samples = measure(&py, root.path()).unwrap();
    fs::write(std::env::var_os(SAMPLE_FILE).unwrap(), samples).unwrap();
}

#[test]
/// An unreadable watch incident leaves just its candidate open and records why.
fn scheduled_close_proof_keeps_scanning_after_an_unreadable_incident() {
    let home = tempfile::tempdir().unwrap();
    let Some(py) = interpreter_with(
        module_path!(),
        "scheduled_close_proof_keeps_scanning_after_an_unreadable_incident",
        |child| {
            pg_worker_core::git_test_support::set_fixture_home(child, home.path());
            child
                .env_remove("PG_KEEPER_POLICY_BIN")
                .env_remove("PG_LANDING_HOSTS")
                .env_remove("PG_CLOSE_PROOF");
        },
    ) else {
        return;
    };
    unreadable_incident(&py).unwrap();
}

/// Supply prepared watch evidence and drive the real Store and scheduled verb.
fn unreadable_incident(py: &Python) -> Result<()> {
    use super::close_proof;
    use crate::{close_proof::LiveEvidence, keeper_policy::refresh_preview::close_proof::Catalog};
    use pg_worker_core::run::chain_record::Activation;

    let root = tempfile::tempdir().unwrap();
    let cursor = root.path().join("merge-close.json");
    let key = "fixture-a:CARD-0000";
    let class = py.module("plangraph.keeper.store")?.attr("Store")?;
    close_proof::bind(py, &class)?;
    let fixture = fixture::with_history(py, root.path(), &cursor, &["fixture-a"], 9)?;
    let query = |sql: &str| {
        fixture
            .writer
            .method("execute", &[&py.text(sql)?, &py.json(&[key])?])
    };
    query("UPDATE items SET note='no deploy needed: fixture' WHERE key=?")?;
    query("INSERT INTO events (seq,ts,key,type,payload,hash) VALUES (1,'2026-12-25T09:00:00Z',?,'incident_appended','{','fixture')")?;

    let store = fixture.handler.attr("server")?.attr("store")?;
    let row: Value = store.method("_item", &[&py.text(key)?])?.decode_json()?;
    let catalog = Catalog::read(root.path().into(), None, false);
    let mut prepared = catalog.prepare(row, None, Ok(None), Default::default(), false);
    let revision = "a".repeat(40);
    prepared.proofs.live.push(LiveEvidence {
        receipt_computer: "fixture-host".into(),
        receipt_activation: "fixture-activation".into(),
        receipt_revision: revision.clone(),
        merge_commit: revision.clone(),
        merged_at_ms: 1,
        observed_at_ms: 2,
        watch_secs: 1,
        incident_during_watch: false,
        install: Activation::watched(
            key.into(),
            revision.clone(),
            "fixture-host".into(),
            "fixture-activation".into(),
            revision,
            2,
            "fixture-digest".into(),
        ),
    });
    close_proof::fixture_prepared(key, prepared);
    fs::write(&cursor, &fixture.seed).unwrap();
    let reply: Value = fixture
        .handler
        .method(
            "_write",
            &[
                &py.text("close_merged_auto")?,
                &py.json(
                    &json!({"refresh":{"apply":true,"scheduled":true,"require_seats":false}}),
                )?,
                &fixture.principal,
            ],
        )?
        .decode_json()?;
    assert_eq!(reply["scan"], "ready", "{reply}");
    let listed = reply["listed"].as_array().unwrap();
    let item = listed.iter().find(|row| row["key"] == key).unwrap();
    assert_eq!(item["state"], "in_review");
    let reason = concat!(
        "evidence_unverified: proof_missing: install watch incidents are unreadable",
        " | item repository is unavailable",
    );
    assert_eq!(item["reason"], reason, "{reply}");
    assert!(
        listed.iter().any(|row| row["key"] == "fixture-a:CARD-0001"),
        "{reply}"
    );
    fixture.drain_audits()?;
    for (sql, expected) in [
        ("SELECT state FROM items WHERE key=?", "in_review"),
        (
            "SELECT msg FROM audit_log WHERE key=? AND action='close_pending'",
            reason,
        ),
    ] {
        let recorded = query(sql)?
            .method("fetchone", &[])?
            .method("__getitem__", &[&py.int(0)?])?;
        assert_eq!(py.decode(&recorded)?, expected);
    }
    Ok(())
}

/// Sample each completed request before any forced Python collection or allocator trim.
fn measure(py: &Python, root: &Path) -> Result<String> {
    let cursor = root.join("merge-close.json");
    let fixture = fixture::new(py, root, &cursor)?;
    let timing = py.module("plangraph.keeper.timing")?;
    let sys = py.module("sys")?;
    let capture = py.module("io")?.method("StringIO", &[])?;
    sys.set("stderr", &capture)?;
    let verb = py.text("close_merged_auto")?;
    let body =
        py.json(&json!({"refresh":{"apply":true,"scheduled":true,"require_seats":false}}))?;
    let label = py
        .module("plangraph.keeper.api_routes")?
        .method("dispatch_label", &[&verb, &body])?;
    let request = || dispatch(py, &fixture, &timing, &verb, &label, &body);
    let mut reference: Option<(Value, Value, Value)> = None;
    let mut samples = String::new();
    let (mut baseline, mut peak) = (0, 0);
    for pass in 0..=5 {
        fs::write(&cursor, &fixture.seed).unwrap();
        capture.method("seek", &[&py.int(0)?])?;
        capture.method("truncate", &[])?;
        let before = Sample::read(&sys)?;
        let started = Instant::now();
        let report = request();
        let elapsed_ms = started.elapsed().as_millis();
        fixture.drain_audits()?;
        let after = Sample::read(&sys)?;
        if pass == 1 {
            baseline = before.rss;
        }
        if pass > 0 {
            peak = peak.max(after.rss);
        }
        let timing_output = py.decode(&capture.method("getvalue", &[])?)?;
        let hold = timing_output
            .lines()
            .find(|line| {
                line.starts_with("keeper: request_timing ")
                    && line.contains("verb=close_merged_auto")
            })
            .and_then(|line| {
                line.split_whitespace()
                    .find_map(|field| field.strip_prefix("hold_ms="))
            });
        record(&mut samples, format!("pass={pass} rss_kib={}:{} live_bytes={}:{} python_blocks={}:{} elapsed_ms={elapsed_ms} hold_ms={}",
            before.rss, after.rss, before.live, after.live, before.blocks, after.blocks,
            hold.unwrap_or("missing")));
        let reply: Value = report
            .map_err(|error| format!("{error}\n{timing_output}"))?
            .decode_json()?;
        assert_eq!(reply["scan"], "ready", "{reply}\n{timing_output}");
        assert_eq!(reply["scan_errors"], json!({}), "{reply}");
        assert!(hold.is_some(), "{timing_output}");
        let decisions = (
            &reply["closed"],
            &reply["listed"],
            &reply["deployment_pending"],
        );
        if let Some(expected) = &reference {
            assert_eq!(
                decisions,
                (&expected.0, &expected.1, &expected.2),
                "{reply}"
            );
        } else {
            assert!(!reply["listed"].as_array().unwrap().is_empty(), "{reply}");
            reference = Some((
                decisions.0.clone(),
                decisions.1.clone(),
                decisions.2.clone(),
            ));
            record(
                &mut samples,
                format!(
                    "closed={} listed={} decisions_sha256={:x}",
                    reply["closed"].as_array().unwrap().len(),
                    reply["listed"].as_array().unwrap().len(),
                    Sha256::digest(serde_json::to_vec(&decisions).unwrap()),
                ),
            );
        }
    }
    record(
        &mut samples,
        format!("before_gc retained_scans_readers={:?}", retained_views(py)?),
    );
    let gc = py.module("gc")?;
    let collected: u64 = gc.method("collect", &[])?.decode_json()?;
    let before_trim = Sample::read(&sys)?;
    record(
        &mut samples,
        format!("after_gc retained_scans_readers={:?}", retained_views(py)?),
    );
    let start = Instant::now();
    // This changes only the isolated measurement process, after the untreated sequence.
    let trim = unsafe { libc::malloc_trim(0) };
    let trim_us = start.elapsed().as_micros();
    let after_trim = Sample::read(&sys)?;
    record(&mut samples, format!("gc_collected={collected} after_gc={before_trim:?} trim={trim} trim_us={trim_us} after_trim={after_trim:?}"));
    assert_releases_views(py, &fixture, &cursor, &gc, request)?;
    assert!(
        peak * 100 <= baseline * 110,
        "post-warm RSS baseline={baseline} KiB, peak={peak} KiB"
    );
    Ok(samples)
}

/// Dispatch a scheduled close under the same request timer as the HTTP handler.
fn dispatch<'py>(
    py: &'py Python,
    fixture: &fixture::Fixture<'py>,
    timing: &Object<'py>,
    verb: &Object<'py>,
    label: &Object<'py>,
    body: &Object<'py>,
) -> Result<Object<'py>> {
    let timer = timing.attr("RequestTimer")?.call(
        &[&fixture.lock, &py.text("write")?],
        &[
            ("verb", verb),
            ("label", label),
            ("principal", &fixture.principal.attr("name")?),
        ],
    )?;
    py.with(&timer, |_| {
        fixture
            .handler
            .method("_write", &[verb, body, &fixture.principal])
    })
}

/// Prove immediate release even when automatic Python collection cannot run.
fn assert_releases_views<'py>(
    py: &'py Python,
    fixture: &fixture::Fixture<'py>,
    cursor: &Path,
    gc: &Object<'py>,
    dispatch: impl Fn() -> Result<Object<'py>>,
) -> Result<()> {
    gc.method("disable", &[])?;
    let result = (|| {
        fs::write(cursor, &fixture.seed).unwrap();
        let successful: Value = dispatch()?.decode_json()?;
        let after_success = retained_views(py)?;
        gc.method("collect", &[])?;
        fs::write(cursor, &fixture.seed).unwrap();
        fixture
            .writer
            .method("execute", &[&py.text("DROP TABLE cards")?])?;
        let failed: Value = dispatch()?.decode_json()?;
        let after_failure = retained_views(py)?;
        let writes = fixture
            .writer
            .method("execute", &[&py.text("SELECT COUNT(*) FROM events")?])?
            .method("fetchone", &[])?
            .method("__getitem__", &[&py.int(0)?])?
            .decode_json::<u64>()?;
        assert_eq!(successful["scan"], "ready", "{successful}");
        assert_eq!(failed["scan"], "failed", "{failed}");
        assert_eq!(failed["phase"], "apply", "{failed}");
        assert_eq!(fs::read(cursor).unwrap(), fixture.seed);
        assert_eq!(writes, 0);
        assert_eq!(
            (after_success, after_failure),
            ((0, 0), (0, 0)),
            "retained (scans, readers) after success and failure"
        );
        Ok(())
    })();
    gc.method("enable", &[])?;
    result
}

/// Count detached Store views holding a merge index before and after Python collection.
fn retained_views(py: &Python) -> Result<(u64, u64)> {
    let store = py.module("plangraph.keeper.store")?.attr("Store")?;
    let builtins = py.module("builtins")?;
    let objects = py.module("gc")?.method("get_objects", &[])?;
    let types = builtins.method("map", &[&builtins.attr("type")?, &objects])?;
    let is_store = py
        .module("functools")?
        .method("partial", &[&py.module("operator")?.attr("is_")?, &store])?;
    let matches = builtins.method("map", &[&is_store, &types])?;
    let views = builtins.method(
        "list",
        &[&py
            .module("itertools")?
            .method("compress", &[&objects, &matches])?],
    )?;
    let none = builtins.attr("None")?;
    let mut scans = 0;
    let mut readers = 0;
    for position in 0..views.method("__len__", &[])?.decode_json()? {
        let view = views.method("__getitem__", &[&py.int(position)?])?;
        if view.attr_or_none("_warmed")?.truth()? {
            if view.attr("conn")?.value == none.value {
                scans += 1;
            } else {
                readers += 1;
            }
        }
    }
    Ok((scans, readers))
}

/// Preserve the measurements on both assertion failure and success in the test harness.
fn record(samples: &mut String, line: String) {
    println!("{line}");
    samples.push_str(&line);
    samples.push('\n');
}

#[derive(Debug)]
struct Sample {
    rss: u64,
    live: usize,
    blocks: u64,
}

impl Sample {
    /// Record resident KiB, glibc in-use and mmap bytes, and CPython allocated blocks.
    fn read(sys: &Object<'_>) -> Result<Self> {
        let rss = fs::read_to_string("/proc/self/status")
            .map_err(|e| e.to_string())?
            .lines()
            .find_map(|line| {
                line.strip_prefix("VmRSS:")?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
            })
            .ok_or("VmRSS unavailable")?;
        // mallinfo2 returns allocator counters by value and needs no caller-provided memory.
        let heap = unsafe { libc::mallinfo2() };
        Ok(Self {
            rss,
            live: heap.uordblks + heap.hblkhd,
            blocks: sys.method("getallocatedblocks", &[])?.decode_json()?,
        })
    }
}
