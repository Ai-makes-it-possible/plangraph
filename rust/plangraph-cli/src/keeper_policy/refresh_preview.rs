//! Run the existing Keeper refresh and close preview in a private, read-only view.
mod options;
mod python;
mod report;
mod repos;
mod scope;

use options::{Options, USAGE};
use pg_worker_core::host_command::capture_with_environment_until;
use python::{Object, Python, Result};
use report::{IndexedLanding, Proposals, Timing};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Run the Keeper preview with local access to its configured PostgreSQL store.
pub(super) fn run(args: &[String]) -> i32 {
    let Some(options) = Options::parse(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    match preview(&options) {
        Ok(ready) => i32::from(!ready),
        Err(error) => {
            eprintln!("keeper-policy merge-refresh: {error}");
            1
        }
    }
}

/// Run the authoritative Python entry points with isolated Git refs and committed DB views.
fn preview(options: &Options) -> Result<bool> {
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
        let session = Session::new(&py, &options.store, &config)?;
        let scope = session.refresh(options)?;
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
        }
        let proposals = session.proposals(&options.project, scope.as_ref())?;
        proposals.print(&session.indexed_landings(&proposals)?);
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

/// Resolve the explicit interpreter while preserving symlinks that identify a venv.
fn interpreter(options: &Options) -> Result<PathBuf> {
    let choice = options
        .python
        .clone()
        .or_else(|| std::env::var_os("PG_KEEPER_PYTHON").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/usr/bin/python3"));
    if choice.components().count() > 1 {
        return std::path::absolute(choice).map_err(|_| "invalid Keeper Python path".into());
    }
    let path = std::env::var_os("PATH").ok_or("cannot locate Keeper Python without PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(&choice))
        .find(|path| path.is_file())
        .ok_or_else(|| "cannot locate the selected Keeper Python executable on PATH".into())
}

/// A venv executable must load its own site-packages even if the executable is a symlink.
fn validate_prefix(py: &Python, sys: &Object<'_>, executable: &Path) -> Result<()> {
    if let Some(venv) = executable
        .parent()
        .and_then(Path::parent)
        .filter(|path| path.join("pyvenv.cfg").is_file())
    {
        let prefix = py.decode(&sys.attr("prefix")?)?;
        if venv.canonicalize().ok() != Path::new(&prefix).canonicalize().ok() {
            return Err(format!(
                "selected Keeper virtualenv {} was not activated (Python prefix {prefix})",
                venv.display()
            ));
        }
    }
    Ok(())
}

/// Locate the shared library belonging to the Python interpreter used by Keeper.
fn shared_library(executable: &Path) -> Result<PathBuf> {
    let mut command = Command::new(executable);
    command.args(["-m", "sysconfig"]).stdin(Stdio::null());
    let output =
        capture_with_environment_until(&mut command, Instant::now() + Duration::from_secs(10))
            .map_err(|_| "cannot query the Keeper Python installation")?;
    if !output.status.success() {
        if !output.stderr.is_empty() {
            eprintln!(
                "{}",
                pg_worker_core::redact::redact(&String::from_utf8_lossy(&output.stderr))
            );
        }
        return Err("cannot query the Keeper Python installation".into());
    }
    let output =
        String::from_utf8(output.stdout).map_err(|_| "invalid Keeper Python configuration")?;
    let get = |key: &str| {
        output.lines().find_map(|line| {
            let (name, value) = line.trim().split_once(" = ")?;
            (name == key).then_some(value.trim_matches(['"', '\'']))
        })
    };
    let directory = get("LIBDIR").ok_or("Keeper Python has no library directory")?;
    let name = get("INSTSONAME")
        .or_else(|| get("LDLIBRARY"))
        .ok_or("Keeper Python has no shared library")?;
    Ok(Path::new(directory).join(name))
}

struct Session<'py> {
    py: &'py Python,
    server: Object<'py>,
    refresh: Object<'py>,
    none: Object<'py>,
    no: Object<'py>,
}

impl<'py> Session<'py> {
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
    fn refresh(&self, options: &Options) -> Result<Option<scope::Selection>> {
        if options.full {
            self.refresh
                .set("SCAN_BUDGET_SECONDS", &self.py.module("math")?.attr("inf")?)?;
        }
        let started = self.py.module("time")?.method("monotonic", &[])?;
        let scope = if options.cursors.is_empty() {
            None
        } else {
            Some(scope::Selection::prepare(self, options)?)
        };
        let build = self.refresh.attr("_build")?;
        let scan = self.server.attr("store")?.attr("warm_merge_scan")?;
        self.py.trace_refresh(&build, &scan, || {
            build.call(&[&self.py.int(0)?, &started], &[])?;
            Ok(scope)
        })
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
                &principal, &project, &bundle, &page_size, &after, &yes, scope,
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

    /// Open and close a committed view for the existing non-applying close evaluation.
    #[allow(clippy::too_many_arguments)]
    fn preview_page(
        &self,
        principal: &Object<'py>,
        project: &Object<'py>,
        bundle: &Object<'py>,
        page_size: &Object<'py>,
        after: &Object<'py>,
        yes: &Object<'py>,
        scope: Option<&scope::Selection>,
    ) -> Result<Object<'py>> {
        let manager = self
            .server
            .attr("read_store")?
            .call(&[], &[("defer_audit", yes)])?;
        let view = manager.method("__enter__", &[])?;
        let result = (|| {
            view.attr("__dict__")?.method("update", &[bundle])?;
            if let Some(scope) = scope {
                scope.bind_page(self, &view, project, after)?;
            }
            let now = view.method("now", &[])?;
            view.method(
                "_close_merged_auto",
                &[
                    principal, project, &self.none, &self.no, &now, &self.no, yes, page_size, after,
                ],
            )
        })();
        manager.method("__exit__", &[&self.none, &self.none, &self.none])?;
        result
    }
}
