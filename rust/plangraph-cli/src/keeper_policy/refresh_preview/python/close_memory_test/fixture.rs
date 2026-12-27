//! Build local repositories and a committed Store fixture for the scheduled close.
use super::super::{
    batch::{invoke, keywords, method},
    Object, Python, Raw, Result,
};
use serde_json::json;
use std::{fs, io::Write, path::Path};

const PROJECTS: [&str; 3] = ["fixture-a", "fixture-b", "fixture-c"];
const ITEMS: usize = 1_200;
const COMMITS: usize = 1_600;
const OPEN: usize = 40;

static READ: super::super::MethodDef = keywords(c"test_close_memory_read", read);
static EXECUTE: super::super::MethodDef = method(c"test_close_memory_execute", execute);

pub(super) struct Fixture<'py> {
    pub(super) handler: Object<'py>,
    pub(super) lock: Object<'py>,
    pub(super) principal: Object<'py>,
    pub(super) writer: Object<'py>,
    audits: Object<'py>,
    apply_audits: Object<'py>,
    pub(super) seed: Vec<u8>,
}

impl Fixture<'_> {
    /// Drain the normal deferred audit queue between requests without a concurrent worker.
    pub(super) fn drain_audits(&self) -> Result<()> {
        while !self.audits.method("empty", &[])?.truth()? {
            self.apply_audits
                .call(&[&self.audits.method("get", &[])?], &[])?;
        }
        Ok(())
    }
}

/// Use the production native bindings and committed-reader context without a listening socket.
pub(super) fn new<'py>(py: &'py Python, root: &Path, cursor: &Path) -> Result<Fixture<'py>> {
    with_history(py, root, cursor, &PROJECTS, COMMITS)
}

/// Build the same committed Store and limit the Git history for focused close tests.
pub(super) fn with_history<'py>(
    py: &'py Python,
    root: &Path,
    cursor: &Path,
    projects: &[&str],
    commits: usize,
) -> Result<Fixture<'py>> {
    let database = py.text(root.join("keeper.db").to_str().unwrap())?;
    let sqlite = py.module("sqlite3")?.attr("Connection")?;
    let class = py.module("builtins")?.method(
        "type",
        &[
            &py.text("FixtureConnection")?,
            &py.arguments(&[&sqlite])?,
            &py.dict()?,
        ],
    )?;
    py.bind_method(&class, "execute", &EXECUTE)?;
    let conn = sqlite_connection(py, &class, &database)?;
    // As in Keeper's PostgreSQL MVCC path, a committed reader stays open while the writer commits.
    let journal = conn
        .method("execute", &[&py.text("PRAGMA journal_mode=WAL")?])?
        .method("fetchone", &[])?
        .method("__getitem__", &[&py.int(0)?])?;
    assert_eq!(py.decode(&journal)?, "wal");
    seed_items(py, &conn, projects)?;
    let mut repos = serde_json::Map::new();
    let mut cursors = serde_json::Map::new();
    for &project in projects {
        let repo = root.join(project);
        let base = history(&repo, project, commits);
        repos.insert(project.into(), json!({"path":repo,"ref":"main"}));
        cursors.insert(project.into(), json!({"tip":base,"unresolved":[]}));
    }
    let seed =
        serde_json::to_vec(&json!({"version":1,"revision":0,"repositories":cursors})).unwrap();
    let git = py
        .module("plangraph.keeper.evidence_git")?
        .method("GitAdapter", &[&py.json(&repos)?])?;
    let ctx = py.dict()?;
    ctx.method("__setitem__", &[&py.text("git")?, &git])?;
    let store = py.module("plangraph.keeper.store")?.attr("Store")?.call(
        &[&conn],
        &[
            ("ctx", &ctx),
            ("clock", &py.select_page(&py.int(1_800_000_000)?)?),
        ],
    )?;
    py.bind_claim_landings()?;
    py.bind_deployment()?;
    py.bind_snapshot_cache()?;
    let api = py.module("plangraph.keeper.api")?;
    let none = py.module("builtins")?.attr("None")?;
    let system = py.text("system")?;
    let principal = py.module("plangraph.keeper.auth")?.method(
        "Principal",
        &[&system, &system, &py.json(&json!([]))?, &none],
    )?;
    let lock = py
        .module("plangraph.keeper.timing")?
        .attr("KeeperLock")?
        .call(
            &[],
            &[("log_timing", &py.module("builtins")?.attr("True")?)],
        )?;
    let ns = py.module("types")?.attr("SimpleNamespace")?;
    let snapshot = ns.call(&[], &[("mark", &py.select_page(&none)?)])?;
    let audits = py.module("queue")?.method("SimpleQueue", &[])?;
    let server = ns.call(
        &[],
        &[
            ("store", &store),
            ("system", &principal),
            ("lock", &lock),
            ("snapshot_writer", &snapshot),
            ("read_path", &database),
            ("read_schema", &none),
            ("read_dsn", &none),
            ("_read_audits", &audits),
        ],
    )?;
    py.module("plangraph.keeper.db")?
        .set("read_transaction", &py.scoped_callable(&READ, &class)?)?;
    let server_type = api.attr("KeeperHTTPServer")?;
    let partial = py.module("functools")?.attr("partial")?;
    let read_store = partial.call(&[&server_type.attr("read_store")?, &server], &[])?;
    let apply_audits = partial.call(&[&server_type.attr("_apply_read_audits")?, &server], &[])?;
    server.set("read_store", &read_store)?;
    let refresh = py
        .module("plangraph.keeper.api_routes")?
        .method("MergeRefresh", &[&server])?;
    server.set("merge_refresh", &refresh)?;
    py.daemon_ready(&py.json(&json!({
        "config":root.join("keeper.json"), "cursor_state":cursor
    }))?)?
    .call(&[&server], &[])?;
    let handler = ns.call(&[], &[("server", &server), ("_need", &none)])?;
    let dispatch = api.attr("KeeperHandler")?.attr("_write")?;
    handler.set(
        "_write",
        &py.module("functools")?
            .method("partial", &[&dispatch, &handler])?,
    )?;
    Ok(Fixture {
        handler,
        lock,
        principal,
        writer: conn,
        audits,
        apply_audits,
        seed,
    })
}

/// Open a connection with the Store's row interface and explicit transaction boundaries.
fn sqlite_connection<'py>(
    py: &'py Python,
    class: &Object<'py>,
    path: &Object<'py>,
) -> Result<Object<'py>> {
    let db = py.module("sqlite3")?;
    let conn = db.attr("connect")?.call(
        &[path],
        &[
            ("isolation_level", &py.module("builtins")?.attr("None")?),
            ("factory", class),
        ],
    )?;
    conn.set("row_factory", &db.attr("Row")?)?;
    Ok(conn)
}

/// Replace only the database transport, retaining Keeper's committed Store view lifecycle.
unsafe extern "C" fn read(none: Raw, args: Raw, _: Raw) -> Raw {
    invoke(none, args, |py, class, args| {
        let conn = sqlite_connection(py, &class, &args.tuple_at(0)?)?;
        for sql in ["PRAGMA query_only=ON", "BEGIN"] {
            conn.method("execute", &[&py.text(sql)?])?;
        }
        py.module("contextlib")?
            .method("closing", &[&conn])
            .map(Some)
    })
}

/// Report the fixture's absent deployment schema through the Postgres catalog probe.
unsafe extern "C" fn execute(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if py.decode(&args.tuple_at(1)?)?
            == "SELECT (to_regclass('keeper_current_deployment') IS NOT NULL)::text"
        {
            return original
                .call_preserving_error(&[&args.tuple_at(0)?, &py.text("SELECT 'false'")?], || {
                    Ok(())
                });
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Load the portable baseline tables and populate open and historical rows with card text.
fn seed_items(py: &Python, conn: &Object<'_>, projects: &[&str]) -> Result<()> {
    let baseline = py.decode(
        &py.module("plangraph.keeper.schema_pg_baseline")?
            .attr("BASELINE")?,
    )?;
    // Pending deployment writes use both alert tables from the Keeper migration.
    let alerts = py.decode(&py.module("plangraph.keeper.schema_pg")?.attr("_V17")?)?;
    let schema = format!(
        "{}{alerts}",
        baseline.split_once("CREATE FUNCTION").unwrap().0
    )
    .replace(" BIGINT GENERATED BY DEFAULT AS IDENTITY", " INTEGER")
    .replace(" COLLATE \"C\"", "");
    conn.method("executescript", &[&py.text(&schema)?])?;
    conn.method(
        "execute",
        &[&py.text("CREATE TABLE cards (key TEXT PRIMARY KEY, risk_tags TEXT)")?],
    )?;
    for &project in projects {
        let rows: Vec<_> = (0..ITEMS)
            .map(|index| {
                let id = format!("CARD-{index:04}");
                json!([
                    format!("{project}:{id}"),
                    project,
                    id,
                    if index < OPEN { "in_review" } else { "done" },
                    format!(
                        "Fixture card {index} for {project}. {}",
                        "Task description and acceptance criteria. ".repeat(32)
                    )
                ])
            })
            .collect();
        conn.method("executemany", &[
            &py.text("INSERT INTO items(key,project,id,state,description,kind,review_tier) VALUES (?,?,?,?,?,'lane','none')")?,
            &py.json(&rows)?,
        ])?;
    }
    Ok(())
}

/// Write real local Git objects with recent delivery trailers and a larger settled history.
fn history(repo: &Path, project: &str, commits: usize) -> String {
    let git = |args: &[&str]| {
        pg_worker_core::git_test_support::command(repo)
            .args(args)
            .output()
            .unwrap()
    };
    fs::create_dir(repo).unwrap();
    assert!(git(&["init", "-qb", "main"]).status.success());
    let mut stream = tempfile::tempfile().unwrap();
    for index in 0..commits {
        let item = if index >= commits - 8 {
            index - (commits - 8)
        } else {
            OPEN + index % (ITEMS - OPEN)
        };
        let message = format!("Fixture delivery {index}\n\nPlan-Item: {project}:CARD-{item:04}");
        write!(stream, "commit refs/heads/main\ncommitter Fixture <fixture> 1700000000 +0000\ndata {}\n{message}\n", message.len()).unwrap();
        let content = format!("fixture {index}");
        write!(
            stream,
            "M 100644 inline src/delivery.rs\ndata {}\n{content}\n\n",
            content.len()
        )
        .unwrap();
    }
    std::io::Seek::rewind(&mut stream).unwrap();
    let output = pg_worker_core::git_test_support::command(repo)
        .args(["fast-import", "--quiet"])
        .stdin(stream)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let base = git(&["rev-list", "--max-parents=0", "HEAD"]);
    assert!(base.status.success(), "{base:?}");
    String::from_utf8(base.stdout).unwrap().trim().to_owned()
}
