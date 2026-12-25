//! Run the existing Keeper refresh and close preview in a private, read-only view.
mod claim_landings;
mod daemon;
pub(crate) mod decision_row;
pub(crate) mod deployment;
mod deployment_graph;
mod installation;
mod lanes;
mod observations;
mod options;
mod python;
mod release;
mod report;
mod repos;
mod scan;
mod scope;
mod seed;
#[cfg(test)]
#[path = "refresh_preview/scope/tests/writer.rs"]
mod writer_tests;

use super::merge_scope::cursor::Ledger;
use installation::{interpreter, shared_library, validate_prefix};
use options::{Options, USAGE};
use python::named_close::NamedPage;
use python::{Object, Python, Result};
use report::{IndexedLanding, Proposals, Timing};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub(super) use daemon::serve;

/// Run the Keeper preview with local access to its configured PostgreSQL store.
pub(super) fn run(args: &[String]) -> i32 {
    let Some(mut options) = Options::parse(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let result = (|| {
        let ledger = options
            .cursor_state
            .as_deref()
            .map(Ledger::read)
            .transpose()?;
        if let Some(ledger) = &ledger {
            options.resume_cursor(ledger)?;
        }
        preview(&options, ledger.as_ref())
    })();
    match result {
        Ok(ready) => i32::from(!ready),
        Err(error) => {
            eprintln!("keeper-policy merge-refresh: {error}");
            1
        }
    }
}

/// Run the authoritative Python entry points with isolated Git refs and committed DB views.
fn preview(options: &Options, ledger: Option<&Ledger>) -> Result<bool> {
    let metadata = fs::metadata(&options.store).map_err(|_| "cannot read Keeper config")?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o777 != 0o600 {
        return Err("Keeper config must be a regular file with mode 0600".into());
    }
    let source = fs::read(&options.store).map_err(|_| "cannot read Keeper config")?;
    let mut config: Value =
        serde_json::from_slice(&source).map_err(|_| "invalid Keeper config JSON")?;
    if !config.is_object() {
        return Err("invalid Keeper config JSON".into());
    }
    // A checkout redirect inherited by Git would bypass the private ref stores.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_QUARANTINE_PATH",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
    ] {
        std::env::remove_var(name);
    }
    std::env::set_var("PYTHONDONTWRITEBYTECODE", "1");
    std::env::set_var(
        "PG_KEEPER_POLICY_BIN",
        std::env::current_exe().map_err(|_| "cannot locate the Keeper policy binary")?,
    );
    let scratch = tempfile::tempdir().map_err(|_| "cannot create private Git workspace")?;
    repos::Repositories::new(scratch.path()).project(&mut config)?;
    let interpreter = interpreter(options)?;
    let py = Python::new(&shared_library(&interpreter)?, &interpreter)?;
    let sys = py.module("sys")?;
    let previous = sys.attr("stderr")?;
    let capture = py.module("io")?.method("StringIO", &[])?;
    sys.set("stderr", &capture)?;
    let result = (|| {
        validate_prefix(&py, &sys, &interpreter)?;
        py.bind_delivery_gate()?;
        let session = Session::new(&py, &options.store, &config)?;
        let scope = session.refresh(options, ledger, true)?;
        let counters = py.decode(&capture.method("getvalue", &[])?)?;
        let mut timing = Timing::parse(&counters)?;
        if let Some(scope) = &scope {
            timing.account_for_scope(scope.candidate_ms, scope.fetch_ms);
        }
        timing.print();
        if timing.outcome != "ready" {
            eprintln!(
                "keeper-policy merge-refresh: scan ended with {}",
                timing.outcome
            );
            return Ok(false);
        }
        if let Some(scope) = &scope {
            scope.verify(&session)?;
            scope.print();
        }
        let proposals = session.proposals(&options.project, scope.as_ref())?;
        proposals.print(&session.indexed_landings(&proposals)?);
        if let (Some(scope), Some(ledger), Some(path)) = (&scope, ledger, &options.cursor_state) {
            scope.verify(&session)?;
            scope.settle(ledger, path)?;
        }
        Ok(true)
    })();
    sys.set("stderr", &previous)?;
    let log = py.decode(&capture.method("getvalue", &[])?)?;
    for line in log
        .lines()
        .filter(|line| !(line.contains("merge_index_refresh") && line.contains(" outcome=")))
    {
        eprintln!("{}", pg_worker_core::redact::redact(line));
    }
    result
}

struct Session<'py> {
    py: &'py Python,
    server: Object<'py>,
    refresh: Object<'py>,
    none: Object<'py>,
    no: Object<'py>,
}

/// Run the existing Keeper client with the native graph and display adapters.
pub(super) fn client(args: &[String]) -> Result<i32> {
    let (executable, rest) = match args {
        [flag, python, separator, rest @ ..] if flag == "--python" && separator == "--" => {
            (Some(PathBuf::from(python)), rest)
        }
        [separator, rest @ ..] if separator == "--" => (None, rest),
        _ => (None, args),
    };
    let executable = installation::executable(executable)?;
    let py = match installation::load(&executable) {
        Ok(py) => py,
        Err(reason) if crate::site::keeper_as::deployment_read_verb(rest) => {
            use std::os::unix::process::CommandExt;
            eprintln!(
                "warning: using the Keeper compatibility client: {}",
                pg_worker_core::redact::redact(&reason.replace(['\r', '\n'], " "))
            );
            let error = std::process::Command::new(executable)
                .args(["-m", "plangraph.keeper.cli"])
                .args(rest)
                .exec();
            return Err(format!(
                "{reason}. Cannot start the Keeper compatibility client: {error}"
            ));
        }
        Err(reason) => return Err(reason),
    };
    let status = py.deployment_client(rest)?;
    let sys = py.module("sys")?;
    for stream in ["stdout", "stderr"] {
        sys.attr(stream)?.method("flush", &[])?;
    }
    Ok(status)
}

impl<'py> Session<'py> {
    /// Use the daemon's actual Store, committed views, adapters and writer lock.
    fn with_server(py: &'py Python, server: &Object<'py>) -> Result<Self> {
        let builtins = py.module("builtins")?;
        let refresh = py
            .module("plangraph.keeper.api_routes")?
            .method("MergeRefresh", &[server])?;
        Ok(Self {
            py,
            server: server.owned(),
            refresh,
            none: builtins.attr("None")?,
            no: builtins.attr("False")?,
        })
    }

    /// Prepare a private Store and bind the daemon's committed-read and refresh methods.
    fn new(py: &'py Python, store: &Path, config: &Value) -> Result<Self> {
        let builtins = py.module("builtins")?;
        let none = builtins.attr("None")?;
        let no = builtins.attr("False")?;
        let config_module = py.module("plangraph.keeper.config")?;
        let path = py.text(store.to_str().ok_or("Keeper config path is not UTF-8")?)?;
        let cfg = config_module.method("load_config", &[&path])?;
        let json = py.module("json")?;
        for name in ["repos", "ci", "decisions_file"] {
            if let Some(value) = config.get(name) {
                let value = json.method("loads", &[&py.text(&value.to_string())?])?;
                cfg.set(name, &value)?;
            }
        }
        let adapters = config_module.method("verifier_context", &[&cfg])?;
        let store = py.module("plangraph.keeper.store")?.attr("Store")?.call(
            &[&none],
            &[
                ("ctx", &adapters),
                ("batch_roots", &cfg.attr("batch_roots")?),
            ],
        )?;
        for field in ["merge_close_decision", "require_seats"] {
            store.set(field, &cfg.attr(field)?)?;
        }
        py.bind_plain_merge_projects(&store, config)?;
        let namespace = py.module("types")?.attr("SimpleNamespace")?;
        let db = cfg.attr("db_options")?;
        let dsn = db.method("get", &[&py.text("dsn")?])?;
        let schema = db.method("get", &[&py.text("schema")?])?;
        let server = namespace.call(
            &[],
            &[
                ("store", &store),
                ("read_path", &cfg.attr("db")?),
                ("read_schema", &schema),
                ("read_dsn", &dsn),
                ("lock", &py.module("threading")?.method("Lock", &[])?),
                (
                    "_read_audits",
                    &py.module("queue")?.method("SimpleQueue", &[])?,
                ),
            ],
        )?;
        let read_store = py
            .module("plangraph.keeper.api")?
            .attr("KeeperHTTPServer")?
            .attr("read_store")?;
        let read_store = py
            .module("functools")?
            .method("partial", &[&read_store, &server])?;
        server.set("read_store", &read_store)?;
        let refresh = py
            .module("plangraph.keeper.api_routes")?
            .method("MergeRefresh", &[&server])?;
        Ok(Self {
            py,
            server,
            refresh,
            none,
            no,
        })
    }

    /// Run the daemon's builder synchronously while collecting otherwise handled failures.
    fn refresh(
        &self,
        options: &Options,
        ledger: Option<&Ledger>,
        trace_errors: bool,
    ) -> Result<Option<scope::Selection>> {
        if options.full {
            self.refresh
                .set("SCAN_BUDGET_SECONDS", &self.py.module("math")?.attr("inf")?)?;
        }
        let started = self.py.module("time")?.method("monotonic", &[])?;
        let scope = if options.cursors.is_empty() && !options.bootstrap {
            None
        } else {
            Some(scope::Selection::prepare(self, options, ledger)?)
        };
        self.build(&started, trace_errors)?;
        Ok(scope)
    }

    /// Build and publish only on this session's private refresh object.
    fn build(&self, started: &Object<'py>, trace_errors: bool) -> Result<()> {
        let build = self.refresh.attr("_build")?;
        self.refresh.set(
            "_read_candidates",
            &self
                .py
                .batch_snapshot(&self.refresh.attr("_read_candidates")?)?,
        )?;
        self.py.bind_release_snapshot(&self.refresh)?;
        let run = || {
            build.call(&[&self.py.int(0)?, started], &[])?;
            Ok(())
        };
        let result = if trace_errors {
            self.py
                .trace_refresh(&build, &self.server.attr("store")?, run)
        } else {
            run()
        };
        self.refresh.delete("_read_candidates")?;
        self.refresh.delete("_read_release_coverage")?;
        result
    }

    /// Evaluate the normal close policy with apply disabled, using a read transaction per page.
    fn proposals(&self, project: &str, scope: Option<&scope::Selection>) -> Result<Proposals> {
        let py = self.py;
        let principal = py.module("plangraph.keeper.auth")?.method(
            "Principal",
            &[
                &py.text("system")?,
                &py.text("system")?,
                &py.module("builtins")?.method("list", &[])?,
                &self.none,
            ],
        )?;
        let project = py.text(project)?;
        let yes = py.module("builtins")?.attr("True")?;
        let bundle = self.refresh.attr("_bundle")?;
        let budget = py.module("plangraph.keeper.timing")?.attr("io_budget")?;
        let page_seconds = py.int(90)?;
        let page_size = py.int(scope::PAGE_SIZE as _)?;
        let mut proposals = Proposals::default();
        let mut after = self.py.module("builtins")?.attr("None")?;
        loop {
            let page_budget = budget.call(&[&page_seconds], &[])?;
            page_budget.method("__enter__", &[])?;
            let page = self.preview_page(
                &principal,
                &project,
                &bundle,
                &page_size,
                &after,
                &yes,
                scope.map(scope::Page::Cursor),
                &self.none,
            );
            page_budget.method("__exit__", &[&self.none, &self.none, &self.none])?;
            let report: Value = page?.decode_json()?;
            let Some(next) = proposals.add(&report)? else {
                return Ok(proposals);
            };
            after = py.text(next)?;
        }
    }

    /// Recover candidate PR associations for refusals whose Keeper rows contain only a key.
    fn indexed_landings(
        &self,
        proposals: &Proposals,
    ) -> Result<BTreeMap<String, BTreeSet<IndexedLanding>>> {
        let keys = proposals.refusal_keys();
        let mut landings: BTreeMap<String, BTreeSet<IndexedLanding>> = BTreeMap::new();
        if keys.is_empty() {
            return Ok(landings);
        }
        let py = self.py;
        let bundle = self.refresh.attr("_bundle")?;
        let warmed = bundle.method("get", &[&py.text("_warmed")?])?;
        let verified = bundle.method("get", &[&py.text("_landings")?])?;
        let projects = py
            .module("builtins")?
            .method("list", &[&warmed.method("keys", &[])?])?;
        let projects: Vec<String> = projects.decode_json()?;
        let empty = py.module("builtins")?.method("list", &[])?;
        for project in projects {
            let project_name = py.text(&project)?;
            let index = warmed.method("get", &[&project_name])?;
            let commits = index.method("get", &[&py.text("commits")?])?;
            for key in &keys {
                let bare = key.split_once(':').map_or(*key, |(_, bare)| bare);
                for name in BTreeSet::from([*key, bare]) {
                    let records = commits.method("get", &[&py.text(name)?, &empty])?;
                    let records: Vec<Value> = records.decode_json()?;
                    for record in records {
                        if let Some(sha) =
                            record["merge"]["sha"].as_str().or(record["sha"].as_str())
                        {
                            let identity = py.arguments(&[&project_name, &py.text(sha)?])?;
                            let observation = verified.method("get", &[&identity])?;
                            let pr = if observation.truth()? {
                                let observation: Value = observation.tuple_at(0)?.decode_json()?;
                                observation["pr"].as_u64()
                            } else {
                                None
                            };
                            landings
                                .entry((*key).to_owned())
                                .or_default()
                                .insert(IndexedLanding {
                                    project: project.clone(),
                                    pr: pr.or(record["merge"]["pr"].as_u64()),
                                    sha: sha.to_owned(),
                                });
                        }
                    }
                }
            }
        }
        Ok(landings)
    }
}

/// Install the daemon's snapshot bindings in the currently attached Keeper interpreter.
#[doc(hidden)]
pub fn bind_embedded_snapshot_cache(_python: pyo3::Python<'_>) -> Result<()> {
    python::bind_embedded_snapshot_cache()
}
