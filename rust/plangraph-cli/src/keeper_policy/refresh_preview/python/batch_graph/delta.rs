//! Compare the prefetched item values and dependency pairs in SQL.
use super::request;
use pyo3::{
    exceptions::PyKeyError,
    prelude::*,
    types::{PyDict, PyList},
};
use std::collections::BTreeSet;

/// Raw values from the committed read, before Keeper hydrates the item rows.
pub(super) struct Snapshot {
    items: String,
    edges: String,
    items_query: &'static str,
    edges_query: &'static str,
    item_changed: String,
}

impl Snapshot {
    /// Read each item once. Keep the original values for the write-side comparison.
    pub(super) fn read<'py>(
        store: &Bound<'py, PyAny>,
        deps: &Bound<'py, PyDict>,
    ) -> PyResult<(Bound<'py, PyList>, Self)> {
        let py = store.py();
        let conn = store.getattr("conn")?;
        request::count_read(py);
        let rows = conn.call_method1("execute", ("SELECT * FROM items ORDER BY key",))?;
        let (items_query, edges_query, item_changed) = (
            "SELECT * FROM jsonb_populate_recordset(NULL::items, ?::jsonb)",
            "SELECT source.key, target.value FROM jsonb_each(?::jsonb) AS source
             CROSS JOIN LATERAL jsonb_array_elements_text(source.value) AS target",
            "ROW(items.*) IS DISTINCT FROM ROW(prior_items.*)".into(),
        );
        #[cfg(test)]
        let (items_query, edges_query, item_changed) = match super::connection::postgres(&conn) {
            true => (items_query, edges_query, item_changed),
            false => (
                "SELECT json_extract(value, '$.key') AS key, value FROM json_each(?)",
                "SELECT source.key, target.value FROM json_each(?) AS source
                 CROSS JOIN json_each(source.value) AS target",
                sqlite_item_changed(&rows)?,
            ),
        };
        let dict = py.get_type::<PyDict>();
        let hydrate = store.getattr("_hydrate")?;
        let stored = PyList::empty(py);
        let items = PyList::empty(py);
        for row in rows.try_iter()? {
            let fields = dict.call1((row?,))?.cast_into::<PyDict>()?;
            let key = fields
                .get_item("key")?
                .ok_or_else(|| PyKeyError::new_err("key"))?;
            let links = deps
                .get_item(key)?
                .unwrap_or_else(|| PyList::empty(py).into_any());
            let item = hydrate.call1((fields.copy()?,))?;
            item.set_item("depends_on", links)?;
            stored.append(fields)?;
            items.append(item)?;
        }
        let dumps = py.import("json")?.getattr("dumps")?;
        let options = PyDict::new(py);
        options.set_item("allow_nan", false)?;
        Ok((
            items,
            Self {
                items: dumps.call((stored,), Some(&options))?.extract()?,
                edges: dumps.call1((deps,))?.extract()?,
                items_query,
                edges_query,
                item_changed,
            },
        ))
    }

    /// Return only keys with added, removed or changed item values or outgoing links.
    pub(super) fn changed(self, conn: &Bound<'_, PyAny>) -> PyResult<BTreeSet<String>> {
        let Self {
            items,
            edges,
            items_query,
            edges_query,
            item_changed,
        } = self;
        let sql = format!(
            "SELECT key FROM (
                WITH prior_items AS MATERIALIZED ({items_query}), prior_edges(src, dst) AS ({edges_query})
                SELECT prior_items.key FROM prior_items LEFT JOIN items ON items.key = prior_items.key
                WHERE items.key IS NULL OR {item_changed}
                UNION
                SELECT key FROM (
                    SELECT key FROM items EXCEPT SELECT key FROM prior_items
                ) AS inserted
                UNION
                SELECT src FROM (
                    SELECT src, dst FROM edges EXCEPT SELECT src, dst FROM prior_edges
                ) AS added
                UNION
                SELECT src FROM (
                    SELECT src, dst FROM prior_edges EXCEPT SELECT src, dst FROM edges
                ) AS removed
             ) AS changed"
        );
        conn.call_method1("execute", (sql, (items, edges)))?
            .try_iter()?
            .map(|row| row?.get_item(0)?.extract())
            .collect()
    }
}

/// SQLite has no typed composite comparison. Use the columns of the original read.
#[cfg(test)]
fn sqlite_item_changed(rows: &Bound<'_, PyAny>) -> PyResult<String> {
    let mut checks = Vec::new();
    for column in rows.getattr("description")?.try_iter()? {
        let name = column?.get_item(0)?.extract::<String>()?;
        let column = format!("items.\"{}\"", name.replace('"', "\"\""));
        let path = format!("$.\"{}\"", name.replace('"', "\\\"")).replace('\'', "''");
        let previous = format!("json_extract(prior_items.value, '{path}')");
        checks.push(format!(
            "{column} IS NOT {previous} COLLATE BINARY OR typeof({column}) <> typeof({previous})"
        ));
    }
    Ok(checks.join(" OR "))
}
