use super::*;

/// The previous release's uncollated conflict target still matches the new unique index.
#[test]
fn telemetry_index_accepts_the_previous_hourly_upsert() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(super::super::database::SCHEMA).unwrap();
    db.execute_batch("INSERT INTO throughput_hourly VALUES('Fixture/Repo',0,1800,1,1)")
        .unwrap();
    let tx = db.transaction().unwrap();
    assert!(index_keys(&tx, "throughput_hourly").unwrap());
    tx.execute(
        "INSERT INTO throughput_hourly VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(repo,bucket) DO UPDATE SET through=excluded.through, commits=excluded.commits,
         items_closed=CASE WHEN ?6 THEN excluded.items_closed ELSE throughput_hourly.items_closed END
         WHERE excluded.through >= throughput_hourly.through",
        rusqlite::params!["fixture/repo", 0, 3600, 2, 2, true],
    )
    .unwrap();
    let rows = super::super::database::query(
        &tx,
        "SELECT * FROM throughput_hourly WHERE repo COLLATE NOCASE=?1",
        "fixture/repo",
    )
    .unwrap();
    assert_eq!(
        rows,
        [json!({"repo":"Fixture/Repo","bucket":0,"through":3600,"commits":2,"items_closed":2})]
    );
}

/// Retain higher-priority legacy evidence even when it predates a case-variant row.
#[test]
fn telemetry_index_keeps_the_authoritative_legacy_row() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    for (table, fields, first, second, winner) in [
        ("throughput_source", "checked", "20", "10", "Fixture/Repo"),
        (
            "throughput_item_landing",
            "landed",
            "20",
            "10",
            "fixture/repo",
        ),
        (
            "throughput_landing_lookup_attempt",
            "attempted",
            "20",
            "10",
            "Fixture/Repo",
        ),
        (
            "throughput_landing_membership_gap",
            "reason, observed_at",
            "'membership_conflict',10",
            "'no_merged_pr',20",
            "Fixture/Repo",
        ),
        (
            "throughput_landing_membership_gap",
            "reason, observed_at",
            "'no_merged_pr',10",
            "'no_merged_pr',20",
            "fixture/repo",
        ),
        (
            "throughput_landing_membership",
            "payload",
            "'first'",
            "'second'",
            "Fixture/Repo",
        ),
        (
            "throughput_pr_time",
            "payload",
            "'first'",
            "'second'",
            "Fixture/Repo",
        ),
    ] {
        tx.execute_batch(&format!(
            "CREATE TABLE {table}(repo TEXT, entry TEXT, {fields}, PRIMARY KEY(repo,entry));
             INSERT INTO {table} VALUES ('Fixture/Repo','same',{first}), ('fixture/repo','same',{second});"
        ))
        .unwrap();
        assert!(index_keys(&tx, table).unwrap());
        let kept = tx
            .query_row(&format!("SELECT repo FROM {table}"), [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap();
        assert_eq!(kept, winner, "{table}");
        tx.execute_batch(&format!("DROP TABLE {table}")).unwrap();
    }
}

/// A move updates the landing envelope and keeps tokens only for surviving measurements.
#[test]
fn telemetry_move_reconciles_tokens_and_replacement_markers_after_collisions() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(super::super::database::SCHEMA).unwrap();
    db.execute_batch("
        CREATE TABLE throughput_harness_session(
            repo TEXT, session_id TEXT, day INTEGER, observed INTEGER, host TEXT, summary TEXT, tokens TEXT,
            PRIMARY KEY(repo,session_id));
        CREATE TABLE throughput_harness_daily(
            repo TEXT, day INTEGER, host TEXT, model TEXT, role TEXT, project TEXT,
            tokens REAL, samples INTEGER, observed INTEGER, PRIMARY KEY(repo,day,host,model,role,project));
        CREATE TABLE throughput_harness_replaced(repo TEXT, session_id TEXT, head TEXT, PRIMARY KEY(repo,session_id));
        CREATE TABLE throughput_landing_membership(
            repo TEXT, landed_sha TEXT, digest TEXT, envelope TEXT, PRIMARY KEY(repo,landed_sha));
        INSERT INTO throughput_landing_membership VALUES
            ('fixture/old','merge','old-digest','{\"repo\":\"fixture/old\"}');
        INSERT INTO throughput_hourly VALUES ('fixture/new',0,3600,2,1);
        INSERT INTO throughput_accept_part VALUES
            ('fixture/old','lost','merge',100,10,'fixture',34,1,0),
            ('fixture/new','lost','merge',100,10,'fixture',NULL,1,0),
            ('fixture/old','kept','merge',100,10,'fixture',45,1,0);
        INSERT INTO throughput_harness_session VALUES
            ('fixture/old','one',0,200,'fixture-node','{\"last\":100}','00000000000000000012'),
            ('fixture/new','one',0,300,'fixture-node','{\"last\":100}','00000000000000000009'),
            ('fixture/old','two',0,200,'fixture-node','{\"last\":100}','00000000000000000015');
        INSERT INTO throughput_harness_replaced VALUES
            ('fixture/old','one','lost'), ('fixture/old','two','kept'),
            ('fixture/new','two','invalid');
    ").unwrap();
    let pending: Vec<_> = tables(&db)
        .unwrap()
        .into_iter()
        .map(|(table, keys)| {
            let quoted = identifier(&table);
            (table, quoted, keys)
        })
        .collect();
    move_rows(&db, pending, "fixture/old", "fixture/new").unwrap();
    let landing: (String, String) = db
        .query_row(
            "SELECT repo,envelope->>'repo' FROM throughput_landing_membership",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(landing, ("fixture/new".into(), "fixture/new".into()));
    let markers: String = db
        .query_row(
            "SELECT group_concat(head) FROM throughput_harness_replaced",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(markers, "kept");
    let rollup: (f64, i64) = db
        .query_row(
            "SELECT tokens,samples FROM throughput_harness_daily",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(rollup, (12.0, 1));
}

/// A discarded accepted charge restores the writer increment to its original attributed day.
#[cfg(unix)]
#[test]
fn telemetry_move_preserves_producer_usage_days_after_an_accepted_part_collision() {
    use super::super::{
        database::SCHEMA, page, run_sessions::Sessions, runs::Inputs, session_store, Env,
    };
    use pg_worker_core::resource_history::{
        harness::{session_tag, Observation, Session, Tokens},
        DAY,
    };
    use rusqlite::params;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("landing.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(SCHEMA).unwrap();
    let old = "fixture/before";
    let new = "fixture/after";
    let cutoff = 2 * DAY + 3600;
    let id = session_tag("fixture-rename-session");
    // Telemetry exports only shipped model names.
    let shipped = |side: &str| {
        if side == "review" {
            "claude-sonnet-5-5"
        } else {
            "gpt-6.2-sol"
        }
    };
    let store = |repo, day, observed, side: &str, role: &str, total| {
        let mut inputs = Inputs::load(&Env::new()).unwrap();
        inputs.sessions = Some(Sessions {
            rows: vec![Observation {
                host: format!("{side}-computer"),
                observed,
                writer_seen: role == "implement",
                session: Session {
                    id: id.clone(),
                    started: Some(DAY + 10),
                    last: Some(day + 60),
                    ended: Some(day + 60),
                    role: Some(role.into()),
                    item: Some(format!("{side}-project:ITEM")),
                    model: Some(shipped(side).into()),
                    tokens: Some(Tokens {
                        total,
                        ..Tokens::default()
                    }),
                    ..Session::default()
                },
            }],
            ..Sessions::default()
        });
        session_store::store(&db, repo, cutoff, &inputs).unwrap();
    };
    store(old, DAY, DAY + 61, "review", "review", 10);
    store(old, 2 * DAY, 2 * DAY + 61, "writer", "implement", 15);
    store(new, DAY, 2 * DAY + 100, "review", "review", 10);
    for (repo, tokens) in [(old, Some(5)), (new, None)] {
        db.execute(
            "INSERT INTO throughput_hourly VALUES(?1,?2,?3,1,0)",
            params![repo, 2 * DAY, cutoff],
        )
        .unwrap();
        db.execute(
            "INSERT INTO throughput_accept_part VALUES(?1,'part','merge',?2,60,'writer-model',?3,1,0)",
            params![repo, 2 * DAY + 200, tokens],
        ).unwrap();
    }
    db.execute(
        "INSERT INTO throughput_harness_accept VALUES(?1,?2,'part')",
        params![old, id],
    )
    .unwrap();
    let env = Env::from([("PLANGRAPH_LANDING_DB".into(), path.display().to_string())]);
    let chart = |repo| {
        page::read(
            root.path(),
            &env,
            repo,
            DAY..=cutoff,
            std::convert::identity,
            |row| page::Dimensions {
                computer: row["host"].as_str().map(str::to_owned),
                ..page::Dimensions::default()
            },
        )
        .into_list()
        .into_iter()
        .find(|chart| serde_json::to_value(chart).unwrap()["id"] == "tokens")
        .unwrap()
    };
    let filtered = |chart: &page::Chart, side: &str| {
        let project = format!("{side}-project");
        let model = shipped(side);
        let computer = format!("{side}-computer");
        chart
            .series
            .iter()
            .filter(|series| {
                series.dimensions.project.as_deref() == Some(project.as_str())
                    && series.dimensions.model.as_deref() == Some(model)
                    && series.dimensions.computer.as_deref() == Some(computer.as_str())
            })
            .flat_map(|series| &series.values)
            .map(|point| (point.at, point.value))
            .collect::<Vec<_>>()
    };
    let total = |chart: &page::Chart| {
        chart
            .series
            .iter()
            .flat_map(|series| &series.values)
            .map(|point| point.value)
            .sum::<f64>()
    };
    let daily = |repo| {
        let mut select = db
            .prepare("SELECT day,tokens FROM throughput_harness_daily WHERE repo=?1 ORDER BY day")
            .unwrap();
        select
            .query_map([repo], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    assert_eq!(daily(old), [(DAY, 10.0), (2 * DAY, 5.0)]);
    let before = chart(old);
    assert_eq!(total(&before), 15.0);
    assert_eq!(filtered(&before, "review"), [(DAY, 10.0)]);
    assert!(filtered(&before, "writer").is_empty());

    let pending = tables(&db)
        .unwrap()
        .into_iter()
        .map(|(table, keys)| {
            let quoted = identifier(&table);
            (table, quoted, keys)
        })
        .collect();
    move_rows(&db, pending, old, new).unwrap();
    assert!(daily(old).is_empty());
    assert_eq!(daily(new), [(DAY, 10.0), (2 * DAY, 5.0)]);
    let links: u64 = db
        .query_row(
            "SELECT count(*) FROM throughput_harness_accept",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(links, 0);
    let after = chart(new);
    assert_eq!(total(&after), 15.0);
    assert_eq!(filtered(&after, "review"), [(DAY, 10.0)]);
    assert_eq!(filtered(&after, "writer"), [(2 * DAY, 5.0)]);
    assert!(!serde_json::to_string(&after).unwrap().contains(&id));
}

/// Two valid estimates for one session cannot both survive a repository rename.
#[test]
fn telemetry_move_retires_a_competing_transcript_charge() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(super::super::database::SCHEMA).unwrap();
    super::super::session_store::prepare_schema(&db).unwrap();
    db.execute_batch(
        "INSERT INTO throughput_hourly VALUES
             ('fixture/before',0,3600,1,0), ('fixture/after',0,3600,1,0);
         INSERT INTO throughput_accept_part VALUES
             ('fixture/before','first','merge-first',100,60,'writer-model',12,1,0),
             ('fixture/after','second','merge-second',200,60,'writer-model',12,1,0);
         INSERT INTO throughput_harness_accept VALUES
             ('fixture/before','same-session','first'),
             ('fixture/after','same-session','second');",
    )
    .unwrap();
    let pending = tables(&db)
        .unwrap()
        .into_iter()
        .map(|(table, keys)| {
            let quoted = identifier(&table);
            (table, quoted, keys)
        })
        .collect();
    move_rows(&db, pending, "fixture/before", "fixture/after").unwrap();
    let links = super::super::database::query(
        &db,
        "SELECT head FROM throughput_harness_accept WHERE repo=?1",
        "fixture/after",
    )
    .unwrap();
    let parts = super::super::database::query(
        &db,
        "SELECT head,tokens FROM throughput_accept_part WHERE repo=?1 ORDER BY head",
        "fixture/after",
    )
    .unwrap();
    assert_eq!(links, [json!({"head":"second"})]);
    assert_eq!(
        parts,
        [
            json!({"head":"first","tokens":null}),
            json!({"head":"second","tokens":12}),
        ]
    );
}
