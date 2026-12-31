use super::*;

pub(super) fn run_checks_evaluating(
    clock: &dyn Clock,
    runtime: Arc<Runtime>,
    store: &Store,
    forced: Option<&str>,
    timeout: Duration,
    (write_checkpoint, write_heartbeat): (
        impl Fn(&Path, &CheckState) -> Result<(), String>,
        impl Fn(&Path, &Heartbeat) -> Result<(), String>,
    ),
    evaluate: Arc<Evaluator>,
) -> Result<RunReport, String> {
    private_dirs(&store.root)?;
    // The half-hour service and independent watcher can be started on the same minute.
    let _runner_lock = atomic::lock_for(&store.root.join("runner"), timeout.saturating_mul(2))
        .map_err(|e| e.to_string())?;
    let now = clock.now();
    let at = timestamp(now);
    let began = Instant::now();
    let mut pending = Pending::new();
    let mut deletion_candidates = Vec::new();
    if let Some(id) = forced {
        if !checks::CHECK_IDS.contains(&id) {
            return Err(format!("unknown scheduled check {id}"));
        }
    }
    // Measure the previous run under the runner lock, before this invocation can renew it.
    let heartbeat_path = store.root.join("heartbeat.json");
    let mut heartbeat: Heartbeat = read_json(&heartbeat_path)?.unwrap_or_default();
    let heartbeat_age = heartbeat.at.map(|at| now.saturating_sub(at.timestamp()));
    let state_dir = store.root.join("state");
    let eligible: BTreeSet<_> = runtime
        .config
        .check
        .iter()
        .filter(|check| check.period > 0 && check.applies(&runtime.roles))
        .map(|check| check.id.clone())
        .collect();
    let mut cleanup_errors = BTreeMap::new();
    let previous = if forced.is_none() {
        let previous = heartbeat.scheduled_checks.replace(eligible.clone());
        let inactive: BTreeSet<_> = runtime
            .config
            .check
            .iter()
            .map(|check| &check.id)
            .chain(heartbeat.checks.keys())
            .chain(previous.iter().flatten())
            .filter(|id| crate::oversight::config::valid_id(id) && !eligible.contains(*id))
            .collect();
        for id in inactive {
            let path = state_dir.join(format!("{id}.json"));
            if let Err(error) = clear_inactive_coverage(&path) {
                let safe = one_line(&pg_worker_core::redact::redact(&error), 100);
                cleanup_errors.insert(
                    id.clone(),
                    format!("inactive checkpoint cleanup failed: {safe}"),
                );
            }
        }
        previous
    } else {
        None
    };
    let mut checkpoints = Checkpoints::new();
    let mut replaced_coverage = BTreeSet::new();
    for check in &runtime.config.check {
        if check.period == 0
            || !forced.map_or_else(|| eligible.contains(&check.id), |id| id == check.id)
        {
            continue;
        }
        let path = state_dir.join(format!("{}.json", check.id));
        let mut state: CheckState = read_json(&path)?.unwrap_or_default();
        let interrupted = previous
            .as_ref()
            .is_some_and(|ids| !ids.contains(&check.id));
        let due = forced.is_some() || is_due(clock, check, state.last_run);
        let reset = state.red_coverage.as_ref().is_some_and(|prior| {
            interrupted
                || heartbeat.pending_coverage_writes.contains(&check.id)
                || coverage_break(&path).try_exists().unwrap_or(true)
                || ledger_broke_coverage(store, &check.id, prior.last_red)
                || (!due && prior.period != check.period)
        });
        if state.red_coverage.is_some() && (reset || due) {
            replaced_coverage.insert(check.id.clone());
        }
        if reset {
            state.red_coverage = None;
        }
        if !due {
            if reset {
                checkpoints.insert(&check.id, (path, state));
            } else {
                deletion_candidates.extend(state.deletion_candidate(check, now));
            }
            continue;
        }
        pending.insert(&check.id, (check, path, state, reset, false));
    }

    // Fence old red coverage before any evaluator can observe a break. If the heartbeat
    // cannot carry the fence, save the coverage reset in the affected checkpoint itself.
    replaced_coverage.retain(|id| !heartbeat.pending_coverage_writes.contains(id));
    heartbeat
        .pending_coverage_writes
        .extend(replaced_coverage.iter().cloned());
    let fence_failed = !replaced_coverage.is_empty()
        && write_heartbeat(&heartbeat_path, &heartbeat)
            .inspect_err(|error| {
                checkpoint_error(
                    &mut cleanup_errors,
                    "heartbeat",
                    "coverage fence write failed",
                    error,
                );
            })
            .is_err();

    if fence_failed {
        for (id, (path, state)) in &mut checkpoints {
            if replaced_coverage.contains(*id) {
                preserve_reset(path, state, id, &write_checkpoint, &mut cleanup_errors);
            }
        }
    }
    let (sender, receiver) = mpsc::channel();
    for (id, (check, path, state, _, started)) in &mut pending {
        if fence_failed && replaced_coverage.contains(*id) {
            // Evaluation can close an existing incident even when storage is unavailable.
            preserve_reset(path, state, id, &write_checkpoint, &mut cleanup_errors);
        }
        let sender = sender.clone();
        let runtime = Arc::clone(&runtime);
        let evaluate = Arc::clone(&evaluate);
        let owns_check = check.clone();
        let prior = state.data.clone();
        let task = move || {
            let context = Context {
                check: &owns_check,
                config: &runtime.config,
                probe: runtime.probe.as_ref(),
                home: &runtime.home,
                host: &runtime.host,
                roles: &runtime.roles,
                env: &runtime.env,
                prior,
                now,
                heartbeat_age,
            };
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| evaluate(&context)))
                    .unwrap_or_else(|_| Err("evaluator panicked".into()));
            let _ = sender.send((owns_check.id, result));
        };
        *started = std::thread::Builder::new()
            .name("oversight-check".into())
            .spawn(task)
            .is_ok();
    }
    drop(sender);
    let results = receive_results(receiver, began + timeout);
    let mut report = RunReport {
        at,
        host: runtime.host.clone(),
        checked: pending.len(),
        blind: 0,
        dropped: 0,
        deletion_candidates,
        elapsed_ms: 0,
        errors: cleanup_errors,
        not_checked: BTreeMap::new(),
        shadow: None,
        diagnostic: None,
        urgent: Vec::new(),
    };
    let active: BTreeSet<_> = pending.keys().copied().collect();
    publication::apply(
        &runtime,
        store,
        (now, at, forced),
        pending,
        &results,
        (&mut heartbeat, &mut report),
        &mut checkpoints,
    )?;
    let mut active_write_failed = false;
    for (id, (path, state)) in checkpoints {
        if let Err(error) = write_checkpoint(&path, &state) {
            checkpoint_error(&mut report.errors, id, "checkpoint write failed", &error);
            report
                .deletion_candidates
                .retain(|candidate| &candidate.check != id);
            if active.contains(id) {
                active_write_failed = true;
                if let Some(evaluation) = heartbeat.checks.get_mut(id).filter(|row| row.at == at) {
                    if evaluation.ok {
                        report.blind += 1;
                        evaluation.ok = false;
                    }
                } else if report.blind == 0 {
                    report.blind += 1;
                }
            }
        } else {
            heartbeat.pending_coverage_writes.remove(id);
            match std::fs::remove_file(coverage_break(&path)) {
                Ok(()) => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => checkpoint_error(
                    &mut report.errors,
                    id,
                    "coverage marker cleanup failed",
                    &error.to_string(),
                ),
            }
        }
    }
    report
        .deletion_candidates
        .sort_unstable_by(|a, b| a.check.cmp(&b.check));
    report.elapsed_ms = began.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    append_report(store, &report)?;
    heartbeat.at = Some(timestamp(clock.now()));
    heartbeat.host.clone_from(&runtime.host);
    heartbeat.runner_version = env!("CARGO_PKG_VERSION").into();
    write_heartbeat(&heartbeat_path, &heartbeat)?;
    if active_write_failed {
        return Err("active oversight checkpoint could not be saved or fenced".into());
    }
    Ok(report)
}

fn coverage_break(path: &Path) -> PathBuf {
    path.with_extension("coverage-break")
}

/// If both state writes fail, fence coverage in a separate file before probing.
fn preserve_reset(
    path: &Path,
    state: &mut CheckState,
    id: &str,
    write_checkpoint: &impl Fn(&Path, &CheckState) -> Result<(), String>,
    errors: &mut BTreeMap<String, String>,
) {
    state.red_coverage = None;
    let Err(error) = write_checkpoint(path, state) else {
        return;
    };
    checkpoint_error(errors, id, "coverage reset write failed", &error);
    let marker = coverage_break(path);
    if !marker.is_file() {
        if let Err(error) = write_json(&marker, &true) {
            checkpoint_error(errors, id, "coverage marker write failed", &error);
        }
    }
}
