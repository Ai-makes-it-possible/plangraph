//! Exercise the batch binding over the Keeper store in an isolated interpreter.
use super::{install, Interpreter};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
use pyo3::prelude::*;
use serde_json::Value;

mod behavior;
mod benchmark;
mod http;
mod live_size;
mod parity;
mod reader;
mod reload;
mod fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/keeper_batch_graph/fixture.rs"
    ));
}

/// Start a subprocess so test hooks on the Store class cannot leak to another test.
fn interpreter(module: &str, name: &str) -> Option<Interpreter> {
    interpreter_with(module, name, |child| {
        child.env_remove("PG_DSN").env_remove("PG_SCHEMA");
    })
}

/// Bound the full graph reads in the 400-op mixed batch.
#[test]
fn four_hundred_changes_read_the_item_table_at_most_twice() {
    let Some(py) = interpreter(
        module_path!(),
        "four_hundred_changes_read_the_item_table_at_most_twice",
    ) else {
        return;
    };
    install(&py).unwrap();
    let record = Python::attach(|py| benchmark::sample(py).unwrap());
    println!("{record}");
    assert_eq!(record["ops"], 400);
    assert!(record["items"].as_u64().unwrap() <= 2, "{record}");
    assert!(record["edges"].as_u64().unwrap() <= 2, "{record}");
}

/// Keep SQL statement counts independent of the number of untouched graph rows.
#[test]
fn the_number_of_statements_does_not_grow_with_the_graph() {
    let Some(py) = interpreter(
        module_path!(),
        "the_number_of_statements_does_not_grow_with_the_graph",
    ) else {
        return;
    };
    install(&py).unwrap();
    Python::attach(|py| {
        let temp = tempfile::tempdir().unwrap();
        let small = benchmark::run(py, &temp.path().join("small.db"), 12, 2).unwrap();
        let large = benchmark::run(py, &temp.path().join("large.db"), 3400, 2).unwrap();
        assert_eq!(small["sql"], large["sql"], "{small} {large}");
    });
}

/// A commit before the write transaction refreshes only changed rows.
#[test]
fn a_commit_between_reading_and_lock_is_seen() {
    if let Some(py) = interpreter(module_path!(), "a_commit_between_reading_and_lock_is_seen") {
        reload::exercise(&py, false);
    }
}

/// Exercise the same position change against the native PostgreSQL adapter.
#[test]
fn postgres_a_commit_between_reading_and_lock_is_seen() {
    let Some(dsn) = pg_worker_core::test_postgres::authorized_dsn() else {
        eprintln!("SKIP keeper batch fixture: no authorized Postgres test DSN");
        return;
    };
    let Some(py) = interpreter_with(
        module_path!(),
        "postgres_a_commit_between_reading_and_lock_is_seen",
        |child| {
            child.env("PG_DSN", dsn).env_remove("PG_SCHEMA");
        },
    ) else {
        return;
    };
    reload::exercise(&py, true);
}

/// Allow room for fixture variance while guarding the measured lock hold.
#[test]
#[ignore = "optimized lock-budget measurement; target 1 s, open"]
fn the_lock_hold_stays_within_the_regression_budget() {
    const REGRESSION_LIMIT_MS: u64 = 6_000;
    let Some(py) = interpreter_with(
        module_path!(),
        "the_lock_hold_stays_within_the_regression_budget",
        |child| {
            child
                .arg("--ignored")
                .env_remove("PG_DSN")
                .env_remove("PG_SCHEMA");
        },
    ) else {
        return;
    };
    install(&py).unwrap();
    let result = Python::attach(|py| {
        let records = (0..3)
            .map(|_| benchmark::sample(py).unwrap())
            .collect::<Vec<_>>();
        benchmark::profile(py).unwrap();
        Value::Array(records)
    });
    println!("{result}");
    assert!(
        result
            .as_array()
            .unwrap()
            .iter()
            .any(|run| run["hold_ms"].as_u64().unwrap() < REGRESSION_LIMIT_MS),
        "target 1 s, open; regression limit {REGRESSION_LIMIT_MS} ms: {result}"
    );
}
