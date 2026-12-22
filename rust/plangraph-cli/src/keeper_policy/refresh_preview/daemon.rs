//! Run scoped automatic closes inside Keeper's existing authenticated writer.
use super::{installation, repos, scope, Ledger, Object, Options, Python, Result, Session};
#[path = "daemon_pages.rs"]
mod daemon_pages;
use daemon_pages::{publish_snapshot, Pages};
pub(super) mod named;
#[cfg(test)]
mod named_tests;
#[cfg(test)]
pub(super) mod test_support;
#[cfg(test)]
#[path = "daemon_tests.rs"]
pub(super) mod tests;
use pg_worker_core::{lockfile, run::record_io};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    config: PathBuf,
    cursor_state: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    apply: bool,
    require_seats: Option<bool>,
    #[serde(default)]
    full: bool,
    #[serde(default)]
    since: BTreeMap<String, String>,
}

/// The replacements in place before `daemon.run` starts the listener, ahead of `ready`.
pub(super) fn before_listening(py: &Python) -> Result<()> {
    py.bind_claim_landings()?;
    py.bind_unlocked_reads()
}

/// Start the installed Keeper daemon with the regular config, locks, and authentication.
pub(in crate::keeper_policy) fn serve(args: &[String]) -> i32 {
    serve_through(args, |_, ready| Ok(ready))
}

/// The whole start of `serve`, with the `ready` hook passed through `hook`.
pub(super) fn serve_through(
    args: &[String],
    hook: impl for<'py> FnOnce(&'py Python, Object<'py>) -> Result<Object<'py>>,
) -> i32 {
    let result = (|| {
        let mut settings = BTreeMap::new();
        let (pairs, remainder) = args.as_chunks::<2>();
        for pair in pairs {
            if !matches!(pair[0].as_str(), "--config" | "--cursor-state" | "--python")
                || settings
                    .insert(pair[0].as_str(), PathBuf::from(&pair[1]))
                    .is_some()
            {
                return Err("invalid Keeper daemon arguments".into());
            }
        }
        if !remainder.is_empty() {
            return Err("expected a value for the Keeper daemon option".into());
        }
        let python = settings.remove("--python");
        let settings = Settings {
            config: settings
                .remove("--config")
                .ok_or("Keeper daemon requires --config")?,
            cursor_state: settings
                .remove("--cursor-state")
                .ok_or("Keeper daemon requires --cursor-state")?,
        };
        let mut options = options(&settings, false);
        options.python = python;
        let executable = installation::interpreter(&options)?;
        let py = Python::new(&installation::shared_library(&executable)?, &executable)?;
        installation::validate_prefix(&py, &py.module("sys")?, &executable)?;
        before_listening(&py)?;
        let config = py.module("plangraph.keeper.config")?.method(
            "load_config",
            &[&py.text(&settings.config.to_string_lossy())?],
        )?;
        let ready = hook(&py, py.daemon_ready(&py.json(&settings)?)?)?;
        let result = py
            .module("plangraph.keeper.daemon")?
            .attr("run")?
            .call(&[&config], &[("ready", &ready)])?
            .decode_json::<i32>();
        result
    })();
    result.unwrap_or_else(|error| {
        eprintln!("keeper-policy serve-merge-refresh: {error}");
        1
    })
}

fn options(settings: &Settings, full: bool) -> Options {
    Options {
        project: String::new(),
        store: settings.config.clone(),
        python: None,
        cursors: BTreeMap::new(),
        retry_keys: BTreeSet::new(),
        full,
        cursor_state: None,
        bootstrap: false,
    }
}

/// Delegate the existing control verbs and provide a separate authenticated native pass.
pub(super) fn control<'py>(
    py: &'py Python,
    server: &Object<'py>,
    settings: &Object<'py>,
    action: &Object<'py>,
) -> Result<Object<'py>> {
    if action
        .method("__contains__", &[&py.text("keys")?])?
        .truth()?
    {
        return named::control(py, server, action);
    }
    let request = action.decode_json::<Request>()?;
    let settings = settings.decode_json::<Settings>()?;
    if request.full && !request.since.is_empty() {
        return Err("a full rebuild does not take cursor seeds".into());
    }
    if request.apply && !request.since.is_empty() {
        return Err("apply does not accept explicit cursor seeds".into());
    }
    let lock = server.attr("lock")?;
    let manager = py
        .module("plangraph.keeper.timing")?
        .method("outside_request_lock", &[&lock])?;
    let result = py.with(&manager, |_| run_pass(py, server, &settings, request));
    py.json(&match result {
        Ok(report) => report,
        Err(error) => json!({"scan": "failed", "within_budget": false, "reason": pg_worker_core::redact::redact(&error)}),
    })
}

fn run_pass(
    py: &Python,
    server: &Object<'_>,
    settings: &Settings,
    mut request: Request,
) -> Result<Value> {
    let mut options = options(settings, request.full);
    let _run = if request.apply {
        Some(lock_pass(&settings.cursor_state)?)
    } else {
        None
    };
    let ledger = Ledger::read(&settings.cursor_state)?;
    options.cursors = std::mem::take(&mut request.since);
    options.bootstrap = !options.full && options.cursors.is_empty();
    if !options.full && (!options.bootstrap || !ledger.repositories().is_empty()) {
        options.resume_cursor(&ledger)?;
    }
    let scratch;
    let session = if request.apply {
        Session::with_server(py, server)?
    } else {
        let mut config: Value = serde_json::from_slice(
            &fs::read(&settings.config).map_err(|_| "cannot read Keeper config")?,
        )
        .map_err(|_| "invalid Keeper config")?;
        if !config.is_object() {
            return Err("invalid Keeper config".into());
        }
        scratch = tempfile::tempdir().map_err(|_| "cannot create private Keeper refs")?;
        repos::Repositories::new(scratch.path()).project(&mut config)?;
        Session::new(py, &settings.config, &config)?
    };
    let failure = py.capture_scan_failures(&session.refresh)?;
    let started = std::time::Instant::now();
    let mut scope = session.refresh(&options, Some(&ledger), false)?;
    let elapsed = started.elapsed();
    let budget = std::time::Duration::from_secs(180);
    let state = py.decode(&session.refresh.attr("state")?)?;
    if state == "failed" {
        let mut reply = py.scan_failure(&session.refresh, &failure)?;
        reply["within_budget"] = json!(false);
        return Ok(reply);
    }
    if state != "ready" || (!request.full && elapsed >= budget) {
        return Err(format!(
            "merge index refresh ended {state} after {:.3} seconds",
            elapsed.as_secs_f64()
        ));
    }
    if let Some(scope) = &mut scope {
        scope.retain_ready(&session)?;
    }
    let mut apply_attempted = false;
    let report = pages(&session, scope.as_ref(), &request, &mut apply_attempted);
    // Individual transactions can commit before a later page or cursor settlement fails.
    if apply_attempted {
        if let Err(error) = publish_snapshot(&session) {
            eprintln!("keeper: merge close snapshot publication failed: {error}");
        }
    }
    let report = report?;
    let mut seeded_from = BTreeMap::new();
    if request.apply {
        let bundle = session.refresh.attr("_bundle")?;
        if let Some(scope) = scope {
            scope.verify(&session)?;
            seeded_from = scope.seeded_from(&ledger);
            scope.settle_applied(
                &ledger,
                &settings.cursor_state,
                &report.closed,
                &report.pending,
                options.bootstrap,
            )?;
        } else {
            let proven_pending = report
                .deployments
                .iter()
                .filter_map(|row| row["key"].as_str())
                .chain(report.parts.iter().filter_map(|row| row["key"].as_str()))
                .map(str::to_owned)
                .collect();
            scope::settle_full(
                &session,
                &bundle,
                &ledger,
                &settings.cursor_state,
                &report.pending,
                &proven_pending,
            )?;
        }
    }
    let mut response = json!({
        "scan": "ready", "elapsed_seconds": elapsed.as_secs_f64(), "within_budget": elapsed < budget,
        "budget_seconds": (!request.full).then_some(budget.as_secs()),
        "closed": report.closed, "listed": report.listed, "would_close": report.would_close,
        "scan_errors": report.errors, "deployment_pending": report.deployments,
        "parts": report.parts, "merged_not_done": report.pending.len(),
    });
    if !seeded_from.is_empty() {
        response["seeded_from"] = json!(seeded_from);
    }
    crate::merge_close::deploy_scan::classify(&mut response);
    if !request.apply {
        super::report::attach_dispositions(&session, &mut response)?;
    }
    Ok(response)
}

fn lock_pass(path: &Path) -> Result<lockfile::LockGuard> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    record_io::ensure_private_dir(parent)
        .map_err(|error| format!("create cursor directory: {error}"))?;
    let name = path
        .file_name()
        .ok_or("invalid cursor path")?
        .to_string_lossy();
    lockfile::try_lock(&parent.join(format!("{name}.pass.lock")))
        .map_err(|error| format!("lock merge close pass: {error}"))?
        .ok_or_else(|| "merge close pass already running".into())
}

/// Select applying and preview pages from the frozen merge index.
fn pages(
    session: &Session<'_>,
    scope: Option<&scope::Selection>,
    request: &Request,
    apply_attempted: &mut bool,
) -> Result<Pages> {
    let py = session.py;
    let apply = request.apply;
    let seats = py.json(&request.require_seats)?;
    let yes = py.module("builtins")?.attr("True")?;
    let bundle = session.refresh.attr("_bundle")?;
    let principal = if apply {
        session.server.attr("system")?
    } else {
        py.module("plangraph.keeper.auth")?.method(
            "Principal",
            &[
                &py.text("system")?,
                &py.text("system")?,
                &py.module("builtins")?.method("list", &[])?,
                &session.none,
            ],
        )?
    };
    let mut pages = Pages::default();
    let mut after = None::<String>;
    loop {
        let cursor = after.as_deref().map(|key| py.text(key)).transpose()?;
        let cursor = cursor.as_ref().unwrap_or(&session.none);
        let timing = py.module("plangraph.keeper.timing")?;
        let budget = timing.method("io_budget", &[&py.int(90)?])?;
        let page = py.with(&budget, |_| {
            if apply {
                *apply_attempted = true;
                if py.split_close(&session.server.attr("store")?)? {
                    return daemon_pages::apply_committed(
                        session,
                        scope.map(scope::Page::Cursor),
                        &principal,
                        &bundle,
                        cursor,
                        &seats,
                    );
                }
                let lock = timing.method(
                    "lock_scope",
                    &[&session.server.attr("lock")?, &py.text("merge_close")?],
                )?;
                py.with(&lock, |_| {
                    apply_page(session, scope, &principal, &bundle, cursor, &yes, &seats)
                })
            } else {
                session.preview_page(
                    &principal,
                    &session.none,
                    &bundle,
                    &py.int(scope::PAGE_SIZE as _)?,
                    cursor,
                    &yes,
                    scope.map(scope::Page::Cursor),
                    &seats,
                )
            }
        })?;
        let page: Value = page.decode_json()?;
        pages.add(&page)?;
        let Some(next) = page["next_after"].as_str() else {
            if !page["next_after"].is_null() {
                return Err("Keeper returned an invalid close cursor".into());
            }
            return Ok(pages);
        };
        if next.is_empty() || after.as_deref().is_some_and(|prior| prior >= next) {
            return Err("Keeper close cursor did not advance".into());
        }
        after = Some(next.to_owned());
    }
}

/// Apply a page against the frozen bundle and restore the writer's previous view.
fn apply_page<'py>(
    session: &Session<'py>,
    scope: Option<&scope::Selection>,
    principal: &Object<'py>,
    bundle: &Object<'py>,
    after: &Object<'py>,
    yes: &Object<'py>,
    seats: &Object<'py>,
) -> Result<Object<'py>> {
    let py = session.py;
    let store = session.server.attr("store")?;
    let fields = store.attr("__dict__")?;
    let saved = fields.method("copy", &[])?;
    let names: Vec<String> = py
        .module("builtins")?
        .method("list", &[&bundle.method("keys", &[])?])?
        .decode_json()?;
    fields.method("update", &[bundle])?;
    let result = (|| {
        if let Some(scope) = scope {
            scope.bind_page(session, &store, &session.none, after)?;
        }
        store.attr("close_merged_auto")?.call(
            &[principal],
            &[
                ("apply", yes),
                ("frozen", yes),
                ("limit", &py.int(scope::PAGE_SIZE as _)?),
                ("after", after),
                ("require_seats", seats),
            ],
        )
    })();
    for name in names
        .iter()
        .map(String::as_str)
        .chain(["_auto_merge_candidates"])
    {
        let key = py.text(name)?;
        if saved.method("__contains__", &[&key])?.truth()? {
            fields.method(
                "__setitem__",
                &[&key, &saved.method("__getitem__", &[&key])?],
            )?;
        } else {
            fields.method("pop", &[&key, &session.none])?;
        }
    }
    if result.is_err() && store.attr_or_none("conn")?.attr_or_none("lost")?.truth()? {
        session
            .server
            .method("fail", &[&py.text("postgres connection lost")?])?;
    }
    result
}
