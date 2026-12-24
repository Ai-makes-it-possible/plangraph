//! The leg-state reading of the collector on a made-up store.

use super::leg_state;
use rusqlite::Connection;
use std::collections::BTreeMap;

/// The newest real observation counts however old it is.
#[test]
fn an_old_booking_is_still_read_and_a_reservation_hides_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legs.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE leg_events (id INTEGER PRIMARY KEY, leg_key TEXT, account TEXT, combo TEXT,
             status INTEGER, body_excerpt TEXT, retry_after_s REAL, reset_at REAL, ts REAL,
             caller TEXT, source TEXT);
         INSERT INTO leg_events (leg_key,status,reset_at,ts,source)
             VALUES ('fixture/one',200,NULL,100,'provider-probe'),
                    ('fixture/one',429,90000,200,'provider-response'),
                    ('fixture/one',0,NULL,9000,'quota-reprobe');",
    )
    .unwrap();
    let env = BTreeMap::from([
        (
            "PLANGRAPH_STATE_DIR".to_owned(),
            dir.path().to_str().unwrap().to_owned(),
        ),
        (
            "PLANGRAPH_FLOW_LEGS".to_owned(),
            "fixture/one,fixture/never-used".to_owned(),
        ),
        (
            "PLANGRAPH_FLOW_LEG_STATE_DB".to_owned(),
            path.to_str().unwrap().to_owned(),
        ),
    ]);

    let rows = leg_state(&env, 10_000).unwrap();

    assert_eq!(rows.as_array().unwrap().len(), 1, "{rows}");
    assert_eq!(rows[0]["status"], 429);
    assert_eq!(rows[0]["observed_at"], 200.0);
}
