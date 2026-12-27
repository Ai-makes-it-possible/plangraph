//! Compare committed row revisions and dependency pairs in SQL.
use super::request;
use pyo3::{
    exceptions::PyKeyError,
    prelude::*,
    types::{PyDict, PyList},
};
use std::collections::BTreeSet;

const REVISION: &str = "_batch_row_revision";

/// Values needed to detect updates, insertions and deletions after a position change.
pub(super) struct Snapshot {
    revisions: String,
    edges: String,
}

impl Snapshot {
    /// Capture the version of each visible tuple while building the ordinary Keeper rows.
    pub(super) fn read<'py>(
        store: &Bound<'py, PyAny>,
        deps: &Bound<'py, PyDict>,
    ) -> PyResult<(Bound<'py, PyList>, Self)> {
        let py = store.py();
        let conn = store.getattr("conn")?;
        request::count_read(py);
        let sql = format!("SELECT items.*, items.xmin::text AS {REVISION} FROM items ORDER BY key");
        let rows = conn.call_method1("execute", (sql,))?;
        let dict = py.get_type::<PyDict>();
        let hydrate = store.getattr("_hydrate")?;
        let revisions = PyDict::new(py);
        let items = PyList::empty(py);
        for row in rows.try_iter()? {
            let fields = dict.call1((row?,))?.cast_into::<PyDict>()?;
            let key = fields
                .get_item("key")?
                .ok_or_else(|| PyKeyError::new_err("key"))?;
            revisions.set_item(
                &key,
                fields
                    .get_item(REVISION)?
                    .ok_or_else(|| PyKeyError::new_err(REVISION))?,
            )?;
            fields.del_item(REVISION)?;
            let links = deps
                .get_item(key)?
                .unwrap_or_else(|| PyList::empty(py).into_any());
            let item = hydrate.call1((fields,))?;
            item.set_item("depends_on", links)?;
            items.append(item)?;
        }
        let dumps = py.import("json")?.getattr("dumps")?;
        Ok((
            items,
            Self {
                revisions: dumps.call1((revisions,))?.extract()?,
                edges: dumps.call1((deps,))?.extract()?,
            },
        ))
    }

    /// Detect even an eventless write, returning only added, removed or updated keys.
    pub(super) fn changed(self, conn: &Bound<'_, PyAny>) -> PyResult<BTreeSet<String>> {
        let Self { revisions, edges } = self;
        let sql =
            "SELECT key FROM (
                WITH prior_items AS MATERIALIZED (SELECT key, value AS revision FROM jsonb_each_text(?::jsonb)),
                     prior_edges(src, dst) AS (
                         SELECT source.key, target.value FROM jsonb_each(?::jsonb) AS source
                         CROSS JOIN LATERAL jsonb_array_elements_text(source.value) AS target
                     )
                SELECT COALESCE(items.key, prior_items.key) AS key
                FROM prior_items FULL JOIN items ON items.key = prior_items.key
                WHERE items.xmin::text IS DISTINCT FROM prior_items.revision
                UNION
                SELECT src FROM (
                    SELECT src, dst FROM edges EXCEPT SELECT src, dst FROM prior_edges
                ) AS added
                UNION
                SELECT src FROM (
                    SELECT src, dst FROM prior_edges EXCEPT SELECT src, dst FROM edges
                ) AS removed
             ) AS changed";
        conn.call_method1("execute", (sql, (revisions, edges)))?
            .try_iter()?
            .map(|row| row?.get_item(0)?.extract())
            .collect()
    }
}
