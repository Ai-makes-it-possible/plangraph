//! Own the PostgreSQL schema and connection settings for one batch graph.
use pyo3::{
    exceptions::PyRuntimeError,
    prelude::*,
    types::{PyCFunction, PyDict},
};
use std::path::PathBuf;

/// Allow slow connection startup in the fixture while keeping database lock waits bounded.
pub(super) fn with_connect_timeout(py: Python<'_>, work: impl FnOnce()) -> PyResult<()> {
    let driver = py.import("psycopg")?;
    let connect = driver.getattr("connect")?.unbind();
    let connect = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let py = args.py();
        let options = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
        options.set_item("connect_timeout", 30)?;
        connect
            .bind(py)
            .call(args, Some(&options))
            .map(Bound::unbind)
    })?;
    let patch = py
        .import("unittest.mock")?
        .getattr("patch")?
        .call_method1("object", (&driver, "connect", connect))?;
    super::in_context(&patch, || {
        work();
        Ok(())
    })
}

/// Own a migrated Keeper schema for one fixture graph.
pub(super) struct Database<'py> {
    pub(super) conn: Bound<'py, PyAny>,
    pub(super) schema: Bound<'py, PyAny>,
    pub(super) dsn: String,
    pub(super) path: PathBuf,
    _root: Option<tempfile::TempDir>,
}

impl<'py> Database<'py> {
    /// Claim a fresh schema before migrating it so cleanup cannot drop an existing schema.
    pub(super) fn new(py: Python<'py>) -> PyResult<Self> {
        let root = tempfile::tempdir()?;
        let mut database = Self::new_at(py, root.path().join("keeper.db"))?;
        database._root = Some(root);
        Ok(database)
    }

    /// Use the caller's logical database path with an isolated PostgreSQL schema.
    pub(super) fn new_at(py: Python<'py>, path: PathBuf) -> PyResult<Self> {
        let dsn = super::batch_dsn();
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
        let name = format!("k_batch_{:032x}", u128::from_ne_bytes(nonce));
        let schema = name.clone().into_pyobject(py)?.into_any();
        let pg = py.import("plangraph.keeper.db_pg")?;
        let raw = pg.call_method1("_connect", (&dsn, 5000))?;
        let conn = pg.call_method1("PgConnection", (&raw, &schema))?;
        if let Err(error) = migrate_schema(&pg, &raw, &name) {
            conn.call_method0("close")?;
            return Err(error);
        }
        Ok(Self {
            conn,
            schema,
            dsn,
            path,
            _root: None,
        })
    }

    /// Open a second writer with the same explicit DSN and schema.
    pub(super) fn connect(&self) -> PyResult<Bound<'py, PyAny>> {
        let py = self.conn.py();
        let options = PyDict::new(py);
        options.set_item("backend", "postgres")?;
        options.set_item("schema", &self.schema)?;
        options.set_item("dsn", &self.dsn)?;
        py.import("plangraph.keeper.db")?
            .call_method("open_db", (&self.path,), Some(&options))
    }
}

/// Claim the schema and disable its autovacuum before tables become visible.
fn migrate_schema(pg: &Bound<'_, PyAny>, raw: &Bound<'_, PyAny>, name: &str) -> PyResult<()> {
    let py = raw.py();
    let execute = raw.getattr("execute")?.unbind();
    let create = format!("CREATE SCHEMA {name}");
    let claim = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let execute = execute.bind(args.py());
        let sql = args.get_item(0)?.extract::<String>()?;
        if sql == "COMMIT" {
            execute.call1(("DO $$ DECLARE tab regclass; BEGIN
                FOR tab IN SELECT oid::regclass FROM pg_catalog.pg_class
                    WHERE relnamespace = current_schema()::regnamespace AND relkind = 'r'
                LOOP EXECUTE format('ALTER TABLE %s SET (autovacuum_enabled = false, \
                    toast.autovacuum_enabled = false)', tab); END LOOP; END $$",))?;
        }
        let cursor = execute.call(args, kwargs)?;
        if sql == "BEGIN" {
            // A duplicate name fails here, before Keeper can migrate an existing schema.
            execute.call1((&create,))?;
        }
        Ok::<_, PyErr>(cursor.unbind())
    })?;
    let connection = py.import("types")?.call_method0("SimpleNamespace")?;
    connection.setattr("execute", claim)?;
    pg.call_method1("migrate", (connection, name))?;
    Ok(())
}

/// An interrupted migration must leave schema creation inside the rolled-back transaction.
pub(crate) fn creates_the_schema_in_the_migration_transaction() {
    super::with_python(|py| check_migration_rollback(py).unwrap());
}

/// Interrupt the real migration body after creating the schema.
fn check_migration_rollback(py: Python<'_>) -> PyResult<()> {
    let pg = py.import("plangraph.keeper.db_pg")?;
    let bootstrap = pg
        .getattr("schema_pg")?
        .getattr("BOOTSTRAP")?
        .extract::<String>()?;
    let mock = py.import("unittest.mock")?;
    let raw = mock.call_method0("Mock")?;
    let execute = raw.getattr("execute")?;
    let cursor = execute.getattr("return_value")?;
    cursor
        .getattr("fetchone")?
        .setattr("return_value", (true,))?;
    let cursor = cursor.unbind();
    let stop = PyCFunction::new_closure(py, None, None, move |args, _| {
        if args.get_item(0)?.extract::<String>()? == bootstrap {
            return Err(PyRuntimeError::new_err("interrupted fixture migration"));
        }
        Ok(cursor.clone_ref(args.py()))
    })?;
    execute.setattr("side_effect", stop)?;

    let error = migrate_schema(&pg, &raw, "k_fixture").unwrap_err();
    assert_eq!(
        error.value(py).str()?.to_str()?,
        "interrupted fixture migration"
    );
    let calls = execute.getattr("call_args_list")?;
    let sql: Vec<String> = calls
        .try_iter()?
        .map(|call| call?.getattr("args")?.get_item(0)?.extract())
        .collect::<PyResult<_>>()?;
    assert_eq!(&sql[..2], ["BEGIN", "CREATE SCHEMA k_fixture"]);
    assert_eq!(sql.last().map(String::as_str), Some("ROLLBACK"));
    assert!(!sql.iter().any(|statement| statement == "COMMIT"));
    Ok(())
}

impl Drop for Database<'_> {
    /// Drop the schema that this fixture created, then close its connection.
    fn drop(&mut self) {
        let result = (|| -> PyResult<()> {
            let py = self.conn.py();
            self.conn.call_method0("rollback")?;
            let sql = py.import("psycopg.sql")?;
            let identifier = sql.call_method1("Identifier", (&self.schema,))?;
            let drop = sql.call_method1("SQL", ("DROP SCHEMA {} CASCADE",))?;
            let statement = drop.call_method1("format", (identifier,))?;
            self.conn
                .getattr("_raw")?
                .call_method1("execute", (statement,))?;
            Ok(())
        })();
        let close = self.conn.call_method0("close");
        if !std::thread::panicking() {
            result.expect("drop the batch fixture schema");
            close.expect("close the batch fixture connection");
        }
    }
}
