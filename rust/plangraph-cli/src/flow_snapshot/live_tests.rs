use super::{pool_windows, read_keeper, Env, READY, SNAPSHOT};
use chrono::{DateTime, Utc};
use serde_json::{json, Map};
use std::path::Path;

#[test]
fn ready_failure_keeps_keeper_snapshot() {
    let mut calls = Vec::new();
    let mut readings = Map::new();
    let mut failures = Map::new();
    let snapshot = json!({"items":[{"key":"demo:A","state":"open","epoch":0,"depends_on":[]}],
                          "activity":[]});
    read_keeper(
        |path| {
            calls.push(path.to_owned());
            match path {
                SNAPSHOT => Ok(snapshot.clone()),
                READY => Err("fixture unavailable".to_owned()),
                _ => panic!("unexpected Keeper request {path}"),
            }
        },
        &mut readings,
        &mut failures,
    );
    assert_eq!(calls, [SNAPSHOT, "v1/ready?fmt=json&agent=true&all=1"]);
    assert_eq!(readings["keeper"], snapshot);
    assert!(readings.get("ready").is_none());
    assert_eq!(failures["ready"], "fixture unavailable");
}

/// The collector reads the quota history through the real adapter and samples the codex pool.
#[test]
fn pool_windows_reports_used_and_pace_of_the_codex_pool() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("quota.sqlite");
    let now = Utc::now().timestamp();
    let at = DateTime::from_timestamp(now - 60, 0).unwrap().to_rfc3339();
    let reset = DateTime::from_timestamp(now + 302_400, 0)
        .unwrap()
        .to_rfc3339();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(&format!(
            "CREATE TABLE quota_snapshots (id INTEGER PRIMARY KEY, provider, connection_id,
               window_key, remaining_percentage, is_exhausted, next_reset_at, created_at);
             INSERT INTO quota_snapshots VALUES
               (1, 'codex', 'a', 'weekly', 80, 0, '{reset}', '{at}');"
        ))
        .unwrap();
    let mut env: Env = std::env::vars().collect();
    env.insert("QUOTA_SNAPSHOT_DB".into(), db.display().to_string());
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let windows = pool_windows(&env, &repo).unwrap();
    assert_eq!(windows[0]["window"], "weekly");
    assert_eq!(windows[0]["used_pct"], 20.0);
    assert!((windows[0]["pace_pct"].as_f64().unwrap() - 50.0).abs() < 1.0);
}
