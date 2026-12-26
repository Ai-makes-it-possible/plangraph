//! Apply the recovery table and persist its effects for one pass.
use super::*;
use std::collections::BTreeSet;

/// One pass of the handler. `save` persists the state before any request leaves.
pub fn step(
    state: &mut FreezeState,
    answer: &Answer,
    flakes: &BTreeMap<String, String>,
    fx: &mut impl Effects,
    fix_task_recent: bool,
    mut save: impl FnMut(&FreezeState) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    let now = answer.at;
    let mut out = refresh_alerts(state, answer, fix_task_recent);
    let free = reconcile(state, now, fx, &mut out);
    save(state)?;
    if !free? {
        return Ok(out);
    }
    if matches!(answer.state, State::Green) && !state.fix_tasks.is_empty() {
        // Main reads green again (any run, any ref, by the latest-generation rule): the fix tasks close.
        for (key, run) in state.fix_tasks.clone() {
            match fx.close_fix_task(&key) {
                Ok(true) => {
                    state.fix_tasks.remove(&key);
                    // A later red of the same run may create a new task.
                    if let Some(b) = state.budgets.get_mut(&run) {
                        b.fix_task = false;
                        b.episodes += 1;
                    }
                    out.push(format!("closed fix task {key}"));
                }
                Ok(false) => (),
                Err(e) => out.push(format!("close pending: {key}: {e}")),
            }
        }
        if state.fix_tasks.is_empty() {
            for b in state.budgets.values_mut() {
                if b.fix_task {
                    b.fix_task = false;
                    b.episodes += 1;
                }
            }
        }
        save(state)?;
    }
    let State::Red { blocking } = &answer.state else {
        return Ok(out);
    };
    let mut ordered: Vec<&Blocking> = blocking.iter().collect();
    ordered.sort_by_key(|b| b.run);
    // A request whose reply was lost is never submitted a second time; its run is skipped so that another
    // blocking run on the ref can be recovered.
    let unresolved: BTreeSet<u64> = state.unresolved.iter().map(|p| p.run).collect();
    for b in ordered {
        if unresolved.contains(&b.run) {
            continue;
        }
        let budget = state.budgets.get(&b.run).cloned().unwrap_or_default();
        let conclusion = fx.latest_conclusion(b.run);
        let diagnosis = if b.run == 0 || b.stalled {
            Diagnosis::default()
        } else {
            fx.diagnose(b.run, b.attempt)
        };
        match decide(b, conclusion.as_deref(), &diagnosis, flakes, &budget) {
            Decision::Wait => continue,
            Decision::NoRun => {
                if raise(
                    state,
                    "main_red_no_push_run",
                    "routing",
                    "no push run exists for the tip".into(),
                    format!("none:{}", answer.tip),
                    now,
                ) {
                    out.push("alert no push run".into());
                }
            }
            Decision::Spent => {
                let id = format!("budget_spent:{}:{}", b.run, b.attempt);
                if raise(
                    state,
                    "recovery_budget_spent",
                    "routing",
                    describe(b),
                    id,
                    now,
                ) {
                    out.push(format!("budget spent: {}", describe(b)));
                }
            }
            Decision::FixTask => {
                // The budget is spent only once the keeper confirmed the task; a failed creation is retried.
                let episode = budget.episodes;
                // The intended identity is persisted before the keeper is asked: a lost reply must not
                // leave a task nobody closes when main turns green.
                let key = fx.fix_task_key(b.run, episode, &diagnosis)?;
                state.fix_tasks.insert(key.clone(), b.run);
                // The run's budget entry exists with the intent, so closing it can advance the episode.
                state.budgets.entry(b.run).or_default();
                save(state)?;
                match fx.fix_task(b.run, episode, &diagnosis) {
                    Ok(_) => {
                        state.budgets.entry(b.run).or_default().fix_task = true;
                        save(state)?;
                        out.push(format!("fix task: run {}", b.run));
                    }
                    Err(e) => out.push(format!("fix task pending: run {}: {e}", b.run)),
                }
                return Ok(out);
            }
            Decision::Act(kind) => {
                let entry = state.budgets.entry(b.run).or_default();
                match kind {
                    Kind::RerunFailed => entry.flake_rerun = true,
                    Kind::RerunAll if entry.stall == 1 => entry.stall = 2,
                    Kind::RerunAll => entry.full_rerun = true,
                    Kind::Cancel => entry.stall = 1,
                }
                state.pending = Some(Pending {
                    run: b.run,
                    kind,
                    attempts_before: b.attempt,
                    requested_at: now,
                });
                // Reserve before requesting: a lost response must not cause another request.
                save(state)?;
                match fx.request(b.run, kind) {
                    Ok(()) => out.push(format!("requested {kind:?} run {}", b.run)),
                    // Only a definitive refusal releases the ref; any other failure leaves the outcome
                    // unknown and the request stays pending until the attempts show it or 10 minutes pass.
                    Err(e) if e.starts_with("refused:") => {
                        state.pending = None;
                        raise(
                            state,
                            "recovery_refused",
                            "routing",
                            format!("GitHub refused {kind:?} for run {}: {e}", b.run),
                            format!("recovery_refused:{}:{kind:?}", b.run),
                            now,
                        );
                        out.push(format!("refused {kind:?} run {}", b.run));
                    }
                    Err(e) => out.push(format!("outcome unknown {kind:?} run {}: {e}", b.run)),
                }
                save(state)?;
                return Ok(out);
            }
        }
    }
    save(state)?;
    Ok(out)
}
