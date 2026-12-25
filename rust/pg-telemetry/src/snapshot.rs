//! One read-only keeper snapshot: the rows every report computes from, and their assembly.
use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use postgres::{Client, IsolationLevel, Transaction};

use crate::{timestamp, Edges, Item, Items};

/// One item row as the reader role selects it.
#[derive(Default)]
pub(crate) struct ItemRow {
    pub key: String,
    pub project: String,
    pub kind: Option<String>,
    pub state: String,
    pub operator: bool,
    pub priority: i64,
    pub estimate: Option<f64>,
    pub detail: Detail,
}

/// What the history reports read beside the flow columns.
#[derive(Default, Clone)]
pub(crate) struct Detail {
    pub wait: Option<String>,
    pub claimed_by: Option<String>,
    pub lease_until: Option<String>,
    pub updated_at: Option<String>,
    pub created_at: Option<String>,
    pub corrects: Option<String>,
    /// Note, description and done criteria, selected for claimed and in-review items only.
    pub text: [Option<String>; 3],
}

/// One event: key, time, type and, for a review close, its payload.
pub(crate) type EventRow = (Option<String>, String, String, Option<String>);

/// One row of the keeper's `alerts` table.
pub(crate) struct AlertRow {
    pub kind: String,
    pub key: Option<String>,
    pub code: Option<String>,
    pub msg: Option<String>,
    pub first_seen: Option<String>,
    pub last_seen: Option<String>,
    pub n: i64,
    pub state: String,
}

/// The assembled graph of one snapshot.
pub(crate) struct Snapshot {
    pub as_of: DateTime<Utc>,
    pub items: Items,
    pub details: BTreeMap<String, Detail>,
    /// Keys the items relation holds more than once, with their row count.
    pub duplicates: BTreeMap<String, usize>,
    pub parents: Edges,
    /// Live dependants of each key.
    pub children: Edges,
    /// Edges with an end that is no item.
    pub unmatched: usize,
    pub events: Vec<EventRow>,
    pub alerts: Vec<AlertRow>,
}

/// Index the rows and derive both edge directions.
pub(crate) fn assemble(
    as_of: DateTime<Utc>,
    rows: Vec<ItemRow>,
    edges: Vec<(String, String)>,
    events: Vec<EventRow>,
    alerts: Vec<AlertRow>,
) -> Snapshot {
    let (mut items, mut details) = (Items::new(), BTreeMap::new());
    let mut duplicates = BTreeMap::new();
    for row in rows {
        if items.contains_key(&row.key) {
            *duplicates.entry(row.key.clone()).or_insert(1) += 1;
        }
        details.insert(row.key.clone(), row.detail);
        items.insert(
            row.key,
            Item {
                project: row.project,
                kind: row.kind,
                state: row.state,
                operator: row.operator,
                priority: row.priority,
                estimate: row.estimate.filter(|v| v.is_finite()).unwrap_or(0.0),
            },
        );
    }
    let (mut parents, mut children, mut unmatched) = (Edges::new(), Edges::new(), 0);
    for (source, target) in edges {
        let item = items.get(&source);
        let target_exists = items.contains_key(&target);
        if item.is_none() || !target_exists {
            unmatched += 1;
        }
        if target_exists && item.is_some_and(|it| !it.terminal()) {
            children
                .entry(target.clone())
                .or_default()
                .insert(source.clone());
        }
        parents.entry(source).or_default().insert(target);
    }
    Snapshot {
        as_of,
        items,
        details,
        duplicates,
        parents,
        children,
        unmatched,
        events,
        alerts,
    }
}

fn item_rows(tx: &mut Transaction, schema: &str) -> Result<Vec<ItemRow>, String> {
    let text = |column: &str| {
        format!("CASE WHEN state IN ('claimed','in_review') THEN {column} END AS {column}")
    };
    let query = format!(
        "SELECT key, project, kind, state, operator, priority, estimate_h, wait, claimed_by,
                lease_until, updated_at, created_at, corrects, {}, {}, {}
         FROM {schema}.items",
        text("note"),
        text("description"),
        text("done_criteria"),
    );
    let rows = tx
        .query(&query, &[])
        .map_err(|_| "cannot read keeper items")?;
    Ok(rows
        .into_iter()
        .map(|row| ItemRow {
            key: row.get(0),
            project: row.get(1),
            kind: row.get(2),
            state: row.get(3),
            operator: row.get::<_, i64>(4) != 0,
            priority: row.get(5),
            estimate: row.get(6),
            detail: Detail {
                wait: row.get(7),
                claimed_by: row.get(8),
                lease_until: row.get(9),
                updated_at: row.get(10),
                created_at: row.get(11),
                corrects: row.get(12),
                text: [row.get(13), row.get(14), row.get(15)],
            },
        })
        .collect())
}

/// Read every report input within one repeatable-read, read-only transaction and one clock.
pub(crate) fn load(client: &mut Client, schema: &str) -> Result<Snapshot, String> {
    let mut tx = client
        .build_transaction()
        .isolation_level(IsolationLevel::RepeatableRead)
        .read_only(true)
        .start()
        .map_err(|_| "cannot begin read-only keeper transaction")?;
    let clock: String = tx
        .query_one(
            "SELECT to_char(transaction_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')",
            &[],
        )
        .map_err(|_| "cannot read keeper transaction time")?
        .get(0);
    let as_of = timestamp(&clock).ok_or("invalid keeper transaction time")?;
    let items = item_rows(&mut tx, schema)?;
    let edges = tx
        .query(&format!("SELECT src, dst FROM {schema}.edges"), &[])
        .map_err(|_| "cannot read keeper edges")?
        .into_iter()
        .map(|row| (row.get(0), row.get(1)))
        .collect();
    let events = tx
        .query(
            &format!(
                "SELECT key, ts, type, CASE WHEN type='review_passed' THEN payload END
                 FROM {schema}.events ORDER BY seq"
            ),
            &[],
        )
        .map_err(|_| "cannot read keeper activity")?
        .into_iter()
        .map(|row| (row.get(0), row.get(1), row.get(2), row.get(3)))
        .collect();
    let alerts = tx
        .query(
            &format!(
                "SELECT kind, key, code, msg, first_seen, last_seen, n, state
                 FROM {schema}.alerts ORDER BY id"
            ),
            &[],
        )
        .map_err(|_| "cannot read keeper alerts")?
        .into_iter()
        .map(|row| AlertRow {
            kind: row.get(0),
            key: row.get(1),
            code: row.get(2),
            msg: row.get(3),
            first_seen: row.get(4),
            last_seen: row.get(5),
            n: row.get(6),
            state: row.get(7),
        })
        .collect();
    tx.commit().map_err(|_| "cannot finish keeper snapshot")?;
    Ok(assemble(as_of, items, edges, events, alerts))
}
