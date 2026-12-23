//! Read the installed benchmark catalog without writing SQLite state.

use rusqlite::{types::ValueRef, Connection, OpenFlags};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{collections::BTreeMap, io::Read, path::PathBuf};

type Row = Map<String, Value>;

#[derive(Deserialize)]
struct Request {
    path: String,
    columns: Vec<(String, BTreeMap<String, String>)>,
    legs: Vec<(String, String)>,
}

/// Test whether the database exposes preferred benchmark observations by effort and harness.
pub(crate) fn has_preferred_view(conn: &Connection) -> Result<bool, rusqlite::Error> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='view' AND name='catalog_benchmark_rows')",
        [],
        |row| row.get(0),
    )
}

/// Return rows and file diagnostics using the established route planner contract.
pub(super) fn read(input: impl Read) -> Result<Value, String> {
    let request: Request = serde_json::from_reader(input).map_err(|error| error.to_string())?;
    match request.open() {
        Ok(rows) => Ok(json!([rows, []])),
        Err(error) => Ok(json!([{}, [format!("{}: {error}", request.path)]])),
    }
}

impl Request {
    /// Read the installed snapshot, then expose aliases only when an explicit row is absent.
    fn open(&self) -> Result<BTreeMap<String, Row>, String> {
        let path = match self.path.strip_prefix("~/") {
            Some(relative) => std::env::home_dir()
                .map(|home| home.join(relative))
                .ok_or("cannot read benchmark database: cannot resolve home directory")?,
            None => PathBuf::from(&self.path),
        };
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(storage_error)?;
        let mut rows = self.load(&conn)?;
        for (model, harness) in &self.legs {
            if !model.contains('/') && !rows.contains_key(model) {
                if let Some(row) = rows.get(&format!("{harness}/{model}")).cloned() {
                    rows.insert(model.clone(), row);
                }
            }
        }
        Ok(rows)
    }

    /// Prefer the installed view and retain the historical table aliases for older catalogs.
    fn load(&self, conn: &Connection) -> Result<BTreeMap<String, Row>, String> {
        let tables = query(conn, "SELECT name FROM sqlite_master WHERE type='table'")?;
        let (table, columns) = self
            .columns
            .iter()
            .find(|(table, _)| {
                matches!(table.as_str(), "catalog_benchmarks" | "model_benchmarks")
                    && tables
                        .iter()
                        .any(|row| row.get("name").and_then(Value::as_str) == Some(table.as_str()))
            })
            .ok_or("missing benchmark table (catalog_benchmarks or model_benchmarks)")?;
        if has_preferred_view(conn).map_err(storage_error)? {
            return preferred(conn);
        }
        let mut models = BTreeMap::<String, Row>::new();
        for mut row in query(conn, &format!("SELECT * FROM {table}"))? {
            let model = row
                .get("model_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| format!("{table} row missing model_id"))?
                .to_owned();
            if let Some(existing) = models.get_mut(&model) {
                existing["benchmark_row_count"] =
                    json!(existing["benchmark_row_count"].as_u64().unwrap_or(0) + 1);
            } else {
                for (original, canonical) in columns {
                    if let Some(value) = row.get(original).cloned() {
                        row.entry(canonical.clone()).or_insert(value);
                    }
                }
                row.insert("benchmark_row_count".into(), json!(1));
                models.insert(model, row);
            }
        }
        Ok(models)
    }
}

/// Retain every preferred cell and expose the legacy index when the catalog carries one.
fn preferred(conn: &Connection) -> Result<BTreeMap<String, Row>, String> {
    let columns = query(conn, "PRAGMA table_info(catalog_benchmarks)")?;
    let mut coding = BTreeMap::new();
    if columns
        .iter()
        .any(|row| row.get("name") == Some(&json!("coding_index")))
    {
        for row in query(
            conn,
            "SELECT model_id, coding_index FROM catalog_benchmarks",
        )? {
            if let (Some(model), Some(value)) = (
                row.get("model_id").and_then(Value::as_str),
                row.get("coding_index").filter(|value| !value.is_null()),
            ) {
                coding.insert(model.to_owned(), value.clone());
            }
        }
    }
    let mut cells = BTreeMap::<String, Vec<Row>>::new();
    for row in query(
        conn,
        "SELECT * FROM catalog_benchmark_rows ORDER BY model_id, effort, harness",
    )? {
        let model = row
            .get("model_id")
            .and_then(Value::as_str)
            .ok_or("catalog_benchmark_rows row missing model_id")?;
        cells.entry(model.into()).or_default().push(row);
    }
    let mut models = BTreeMap::new();
    for (model, values) in cells {
        let mut base = values
            .iter()
            .find(|row| {
                row.get("legacy")
                    .and_then(Value::as_i64)
                    .is_some_and(|flag| flag != 0)
            })
            .unwrap_or(&values[0])
            .clone();
        base.insert(
            "aa_intelligence".into(),
            base.get("score").cloned().unwrap_or(Value::Null),
        );
        if base.get("cost_per_task_usd").is_some_and(Value::is_null) {
            base.remove("cost_per_task_usd");
        }
        if let Some(value) = coding.remove(&model) {
            base.insert("coding_index".into(), value);
        }
        base.insert("benchmark_row_count".into(), json!(values.len()));
        base.insert("benchmark_rows".into(), json!(values));
        models.insert(model, base);
    }
    Ok(models)
}

/// Read the supported numeric, text and null SQLite values without changing their field names.
fn query(conn: &Connection, sql: &str) -> Result<Vec<Row>, String> {
    let mut statement = conn.prepare(sql).map_err(storage_error)?;
    let names = statement
        .column_names()
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    let mut query = statement.query([]).map_err(storage_error)?;
    let mut rows = Vec::new();
    while let Some(source) = query.next().map_err(storage_error)? {
        let mut row = Map::new();
        for (index, name) in names.iter().enumerate() {
            let value = match source.get_ref(index).map_err(storage_error)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(value) => json!(value),
                ValueRef::Real(value) => json!(value),
                ValueRef::Text(bytes) => json!(std::str::from_utf8(bytes).map_err(storage_error)?),
                ValueRef::Blob(_) => {
                    return Err(storage_error("unsupported binary benchmark value"))
                }
            };
            row.entry(name.clone()).or_insert(value);
        }
        rows.push(row);
    }
    Ok(rows)
}

/// Keep database failures separate from missing coverage for individual models.
fn storage_error(error: impl std::fmt::Display) -> String {
    format!("cannot read benchmark database: {error}")
}
