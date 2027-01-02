//! Run scoped automatic closes inside Keeper's existing authenticated writer.
use super::{installation, python::scheduled_close, repos, scope};
use super::{Ledger, Object, Options, Python, Result, Session};
#[path = "daemon_pages.rs"]
mod daemon_pages;
use daemon_pages::{publish_snapshot, Pages};
mod admission;
mod portion;
use super::refusals;
use admission::{failed, lock_pass, refreshing, Request};
pub(super) mod named;
#[cfg(test)]
mod named_tests;
#[cfg(test)]
mod scheduled_tests;
#[cfg(test)]
pub(super) mod test_support;
#[cfg(test)]
#[path = "daemon_tests.rs"]
pub(super) mod tests;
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
    #[serde(default)]
    ready_file: Option<PathBuf>,
}

/// Start the installed Keeper daemon with the regular config, locks, and authentication.
pub(in crate::keeper_policy) fn serve(args: &[String]) -> i32 {
    crate::keeper_policy::signal_sender::record_senders();
    let result = (|| {
        let mut settings = BTreeMap::new();
        let (pairs, remainder) = args.as_chunks::<2>();
        for pair in pairs {
            if !matches!(
                pair[0].as_str(),
                "--config" | "--cursor-state" | "--python" | "--ready-file"
            ) || settings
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
            ready_file: settings.remove("--ready-file"),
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
        py.bind_claim_landings()?;
        py.bind_deployment()?;
        py.bind_snapshot_cache()?;
        let config = py.module("plangraph.keeper.config")?.method(
            "load_config",
            &[&py.text(&settings.config.to_string_lossy())?],
        )?;
        super::deployment::verify_startup(&py, &settings.config)?;
        // The server answers requests before `ready`, so the commit map is bound first.
        py.bind_commit_aliases(&config)?;
        let settings = py.json(&settings)?;
        py.run_daemon(&config, &settings)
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
    let mut apply_started = false;
    let result = py.with(&manager, |_| {
        run_pass(py, server, &settings, request, &mut apply_started)
    });
    py.json(&match result {
        Ok(report) => report,
        Err(error) => failed(&error, apply_started),
    })
}

fn run_pass(
    py: &Python,
    server: &Object<'_>,
    settings: &Settings,
    mut request: Request,
    apply_started: &mut bool,
) -> Result<Value> {
    // The owner's marker stops an unnamed apply; a dry run still lists what it would close.
    let held = scheduled_close::held(py)?;
    if held && request.apply {
        return Err(scheduled_close::HELD.into());
    }
    let mut options = options(settings, request.full);
    let _run = if request.apply {
        Some(lock_pass(&settings.cursor_state)?)
    } else {
        None
    };
    if request.apply && request.scheduled {
        if let Some(pending) = refreshing(py, server)? {
            return Ok(pending);
        }
    }
    let ledger = Ledger::read(&settings.cursor_state)?;
    options.seed(std::mem::take(&mut request.since), &ledger)?;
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
        Session::new(py, &settings.config, &config, false)?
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
    let mut moved = match &mut scope {
        Some(scope) => scope.retain_ready(&session)?,
        None => Vec::new(),
    };
    let mut install_faults = Vec::new();
    // A failed retry leaves the duty owed and never stops the closes.
    if request.apply {
        super::release::watch::tick(&session);
        // The tick may have rewritten receipts: no verdict read before it decides a close.
        super::release::closing::forget();
        if let Err(error) = py.retry_unresolved_duties(&session.server) {
            eprintln!("keeper: deployment duty retry failed: {error}");
        }
        // Only the scheduled pass records a failed watch; a named close never does.
        if request.scheduled {
            match py.record_install_faults(&session.server) {
                Ok(open) => install_faults = open,
                Err(error) => eprintln!("keeper: install fault record failed: {error}"),
            }
        }
    }
    let position = (request.apply && !request.full && request.scheduled)
        .then(|| portion::Position::beside(&settings.cursor_state));
    let mut resumed = Next::default();
    // Where this pass takes up the list: keys up to it belong to earlier portions.
    let started_at = position.as_ref().and_then(|position| position.read());
    if position.is_some() {
        if let Some(scope) = scope.as_mut() {
            scope.use_memory(refusals::Memory::load(&refusals::Memory::beside(
                &settings.cursor_state,
            )));
        }
    }
    let report = pages(
        &session,
        scope.as_ref(),
        &request,
        apply_started,
        position.as_ref(),
        &mut resumed,
    );
    // Individual transactions can commit before a later page or cursor settlement fails.
    if *apply_started {
        if let Err(error) = publish_snapshot(&session) {
            eprintln!("keeper: merge close snapshot publication failed: {error}");
        }
    }
    let mut report = report?;
    // Keys of this portion's scope that no page reached stay owed and are counted.
    let unlooked = match (&resumed.after, scope.as_ref()) {
        (Some(after), Some(scope)) => scope.keys_after(after),
        _ => Vec::new(),
    };
    report.pending.extend(unlooked.iter().cloned());
    let mut skipped = 0;
    let mut remembered = None;
    let mut retained = std::collections::BTreeSet::new();
    if let Some(scope) = scope.as_ref() {
        let mut memory = scope.take_memory();
        if memory.active() {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs());
            memory.settle(&report.listed, &report.closed, now);
            for row in memory.skipped() {
                if let Some(key) = row["key"].as_str() {
                    report.pending.insert(key.to_owned());
                }
                report.listed.push(row);
                skipped += 1;
            }
            remembered = Some(memory);
        }
    }
    let mut seeded_from = BTreeMap::new();
    if request.apply {
        let bundle = session.refresh.attr("_bundle")?;
        if let Some(mut scope) = scope {
            moved.extend(scope.retain_ready(&session)?);
            seeded_from = scope.seeded_from(&ledger);
            retained = scope.settle_applied(
                &ledger,
                &settings.cursor_state,
                &report.closed,
                &report.pending,
                options.bootstrap,
                |key| {
                    started_at.as_deref().is_none_or(|start| key > start)
                        && resumed.after.as_deref().is_none_or(|end| key <= end)
                },
            )?;
        } else {
            let proven_pending = report
                .deployments
                .iter()
                .filter_map(|row| row["key"].as_str())
                .chain(report.parts.iter().filter_map(|row| row["key"].as_str()))
                .map(str::to_owned)
                .collect();
            moved.extend(scope::settle_full(
                &session,
                &bundle,
                &ledger,
                &settings.cursor_state,
                &report.pending,
                &proven_pending,
            )?);
        }
    }
    // Only now, with the ledger holding what this pass left open, may the position and the
    // remembered refusals move: a pass that ended earlier looks at the same portion again.
    if let Some(memory) = remembered {
        if let Err(error) = memory.save() {
            eprintln!("keeper: {error}");
        }
    }
    if let Some(position) = position.as_ref() {
        position.advance(resumed.after.as_deref())?;
    }
    let merged_not_done = if position.is_some() {
        portion::owed(&report.pending, &retained)
    } else {
        report.pending.len()
    };
    report.name_moved(moved);
    let mut response = json!({
        "scan": "ready", "elapsed_seconds": elapsed.as_secs_f64(), "within_budget": elapsed < budget,
        "budget_seconds": (!request.full).then_some(budget.as_secs()),
        "closed": report.closed, "listed": report.listed, "would_close": report.would_close,
        "scan_errors": report.errors, "deployment_pending": report.deployments,
        "parts": report.parts, "merged_not_done": merged_not_done,
    });
    // Every portioned pass says so, the last one too.
    if position.is_some() {
        response["portion"] = json!({
            "complete": resumed.after.is_none(), "not_yet_looked": unlooked.len(),
            "closed": report.closed.len(), "refused": report.listed.len(), "skipped": skipped,
        });
    }
    if !seeded_from.is_empty() {
        response["seeded_from"] = json!(seeded_from);
    }
    // Closes whose watch failed since and that no open regression item answers.
    if !install_faults.is_empty() {
        response["install_faults"] = json!(install_faults);
    }
    if !request.apply {
        response["held"] = json!(held);
        super::report::attach_dispositions(&session, &mut response)?;
    }
    Ok(response)
}

/// Select applying and preview pages from the frozen merge index.
fn pages(
    session: &Session<'_>,
    scope: Option<&scope::Selection>,
    request: &Request,
    apply_attempted: &mut bool,
    position: Option<&portion::Position>,
    resumed: &mut Next,
) -> Result<Pages> {
    let py = session.py;
    let apply = request.apply;
    // A pass with no operator asks for seats unless the request waives them.
    let seats = py.json(&request.require_seats.unwrap_or(true))?;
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
    let mut one_page = |after: Option<&str>| -> Result<Option<String>> {
        let cursor = after.map(|key| py.text(key)).transpose()?;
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
        match page["next_after"].as_str() {
            Some(next) => Ok(Some(next.to_owned())),
            None if page["next_after"].is_null() => Ok(None),
            None => Err("Keeper returned an invalid close cursor".into()),
        }
    };
    let Some(position) = position else {
        portion::walk_all(&mut one_page)?;
        return Ok(pages);
    };
    let walked = portion::walk(
        position.read(),
        portion::PORTION,
        std::time::Instant::now,
        &mut one_page,
    )?;
    resumed.after = walked.next;
    Ok(pages)
}

/// Where a bounded pass stopped.
#[derive(Default)]
struct Next {
    after: Option<String>,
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
