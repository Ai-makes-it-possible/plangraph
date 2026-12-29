//! The keeper and run reads of one tick, before admission is decided.
use super::*;

/// Read the ready work and the runs, decide, and add the rows the reads held back.
pub(super) fn decision(home: &Path, env: &Env, o: &Options, state: &Path) -> Result<Value, String> {
    decision_for_pick(home, env, o, state, None)
}

/// Decide from the latest Keeper memory, narrowing a named launch to the saved roster.
pub(super) fn decision_for_pick(
    home: &Path,
    env: &Env,
    o: &Options,
    state: &Path,
    named: Option<&picks::Saved>,
) -> Result<Value, String> {
    let off = feeder_off(home);
    let mut policy = load_policy(&o.policy)?;
    if !(1..TICK_LAUNCH_SECS).contains(&policy.tick_budget_seconds) {
        return Err("invalid tick_budget_seconds".into());
    }
    let _deadline = o.started.map(|start| {
        Deadlines {
            work: start + Duration::from_secs(policy.tick_budget_seconds),
            launch: start + Duration::from_secs(TICK_LAUNCH_SECS),
            hard: start + Duration::from_secs(TICK_DEADLINE_SECS),
        }
        .install()
    });
    if !o.repo.is_absolute() {
        return Err("repo must be an absolute checkout path".into());
    }
    let local = sources::registry_policy(home, &mut policy)?;
    let host = sources::host_override(env).or(local.as_deref());
    let computer = host.map(|host| canonical_host(host, &policy));
    if let Some(host) = host {
        if sources::non_writer_host(home, host, &policy)? {
            return Ok(json!({"decision":"excluded","reason":"non_writer_host",
                             "host":canonical_host(host, &policy),"refusals":[]}));
        }
    }
    let sources::Inventory {
        runs: running,
        mut ready,
        snapshot,
        writers_unread,
    } = sources::runs(
        env,
        &o.repo,
        state,
        home,
        o.dry || off,
        // A dry tick that records nothing stores nothing either.
        !o.dry || o.record_shadow,
        computer.as_deref().map(|computer| (computer, &policy)),
    )?;
    let claiming = claim_env(env);
    let keeper = Logins::new(env, &claiming);
    if named.is_some() {
        policy.batch_max_items = 1;
    }
    let snapshot = if named.is_some() {
        keeper.call("snapshot?fmt=json", None)?
    } else {
        snapshot
    };
    let inventory = selection::Prerequisites::read(&snapshot)?;
    selection::scope_ready_lanes(&mut ready, &snapshot);
    if let Some(pick) = named {
        let fixture = pick.validate(&o.repo, &inventory)?;
        let items = ready["items"].as_array_mut().expect("validated items");
        items.retain(|row| pick.keys().any(|key| row["key"] == key));
        for row in items {
            row["files"] = pick.input.card["files"].clone();
        }
        if !pick.matches_ready(&ready, &inventory) {
            return Err("item_changed".into());
        }
        if let Some(reason) =
            specs::pick_fixture(&o.repo, computer.as_deref().unwrap_or("unknown"), fixture)
        {
            return Err(reason);
        }
    }
    let parked = inventory.filter(&mut ready, "plangraph");
    let (admitted, skipped) = if named.is_some() {
        (ready.clone(), Vec::new())
    } else {
        super::with_spec_write_sets(&ready, &o.repo)
    };
    let mut row = decide(
        home,
        env,
        o,
        state,
        policy,
        local.as_deref(),
        off,
        &admitted,
        &running,
        writers_unread,
        Some(&keeper),
        o.trial_pick.then_some(&inventory),
    )?;
    if !parked.is_empty() {
        let mut all = row["parked"].as_array().cloned().unwrap_or_default();
        all.extend(parked);
        row["parked"] = json!(all);
    }
    if !skipped.is_empty() {
        let mut all = row["skipped"].as_array().cloned().unwrap_or_default();
        all.extend(skipped);
        row["skipped"] = json!(all);
    }
    Ok(row)
}

/// Try a bounded single-item pick after the ordinary decision has been computed.
#[allow(clippy::too_many_arguments)]
pub(super) fn trial_pass(
    row: &mut Value,
    snapshot: &selection::Prerequisites<'_>,
    ready: &Value,
    runs: &[Run],
    facts: &HostFacts,
    policy: &Policy,
    rules: &Path,
    reviews: &Path,
    adapter: &mut Adapters<'_, impl Transport>,
    spawner: &Path,
    at: i64,
    route: impl Fn(&[Task]) -> Option<writer_order::Selection>,
    reasons: &[String],
) {
    let cap = Instant::now() + Duration::from_secs(5);
    let end = work_deadline().map_or(cap, |work| work.min(cap));
    let _budget = Deadlines {
        work: end,
        launch: end,
        hard: end,
    }
    .install();
    if adapter.time_left() {
        if let Some(result) =
            picks::trial_dispatch(&adapter.state, spawner, at, adapter).transpose()
        {
            publish_trial_pick(row, result);
            picks::omit_inputs(row);
            return;
        }
    }
    let mut skipped = Vec::new();
    let repo = adapter.repo.clone();
    let attempt = if !adapter.time_left() {
        Err("trial_budget".into())
    } else if let Some(reason) = reasons.iter().find(|reason| *reason != "provider_quota") {
        Err(reason.clone())
    } else {
        trial_proposal(
            ready,
            snapshot,
            runs,
            facts,
            policy,
            rules,
            &repo,
            reviews,
            adapter,
            route,
            reasons,
            &mut skipped,
        )
    };
    let (selected, mut proposal) = match attempt {
        Ok((base, candidate, decision)) => (Some((base, candidate)), decision),
        Err(reason) => (None, json!({"reason":reason})),
    };
    row["trial_reason"] = proposal["reason"].clone();
    if let Some(skips) = proposal["skipped"].as_array_mut() {
        skipped.append(skips);
    }
    proposal["skipped"] = json!(skipped);
    if adapter.time_left() {
        let pick = picks::record(
            &adapter.state,
            spawner,
            &repo,
            at,
            snapshot,
            &proposal,
            selected,
            adapter,
        );
        if !adapter.time_left() {
            row["trial_reason"] = json!("trial_budget");
        }
        publish_trial_pick(row, pick);
    } else {
        row["trial_reason"] = json!("trial_budget");
        row["waiting_pick"] = picks::waiting(&adapter.state, at).unwrap_or(Value::Null);
    }
    if !skipped.is_empty() {
        let mut all = row["skipped"].as_array().cloned().unwrap_or_default();
        all.extend(skipped);
        row["skipped"] = json!(all);
    }
    // The timer journals stdout, so only the private pick retains the launch inputs.
    picks::omit_inputs(row);
}

/// Surface a blocked dispatch separately from an authorization that is still waiting.
fn publish_trial_pick(row: &mut Value, pick: Result<picks::TrialPick, String>) {
    match pick {
        Ok(picks::TrialPick::Empty) => row["waiting_pick"] = Value::Null,
        Ok(picks::TrialPick::Waiting(pick)) => row["waiting_pick"] = pick,
        Ok(picks::TrialPick::Dispatching(reason)) => {
            row["trial_reason"] = json!(reason);
            row["waiting_pick"] = Value::Null;
        }
        Err(error) => row["pick_state_error"] = json!(error),
    }
}

/// Bind each inspected candidate and the selected proposal to the same launch commit.
#[allow(clippy::too_many_arguments)]
fn trial_proposal<'a>(
    ready: &Value,
    snapshot: &selection::Prerequisites<'a>,
    runs: &[Run],
    facts: &HostFacts,
    policy: &Policy,
    rules: &Path,
    repo: &Path,
    reviews: &Path,
    adapter: &mut impl Launch,
    route: impl Fn(&[Task]) -> Option<writer_order::Selection>,
    reasons: &[String],
    skipped: &mut Vec<Value>,
) -> Result<(String, picks::Candidate<'a>, Value), String> {
    let (base, tree) = specs::pick_tree(repo)?;
    if let Err(start_disk::NoStart::Full(reason) | start_disk::NoStart::Fault(reason)) =
        adapter.may_start(runs, policy)
    {
        return Err(reason);
    }
    let rules = if rules.is_absolute() {
        rules
            .strip_prefix(repo)
            .map_err(|_| "house rules not on main")?
    } else {
        rules
    };
    if !rules
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err("house rules not on main".into());
    }
    let rules = tree.file(rules).map_err(|_| "house rules not on main")?;
    let limit = policy.batch_max_items.min(MAX_BATCH_ITEMS);
    let mut policy = policy.clone();
    policy.batch_max_items = 1;
    policy.one_start = true;
    policy.pick_input = true;
    policy.trial_pick = true;
    let items = ready["items"].as_array().expect("validated items");
    for item in selection::eligible(ready, runs)
        .unwrap_or_default()
        .into_iter()
        .take(limit)
    {
        if !adapter.time_left() {
            return Err("trial_budget".into());
        }
        let ready_item = items
            .iter()
            .find(|row| row["key"] == item.key)
            .expect("selected item");
        let candidate = match picks::eligible_item(repo, &tree, snapshot, ready_item) {
            Ok(candidate) => candidate,
            Err(reason) => {
                skipped.push(json!({"item_key":item.key,"reason":reason,"trial_pick":true}));
                continue;
            }
        };
        if let Some(reason) = specs::pick_fixture(repo, &facts.host, candidate.fixture) {
            skipped.push(json!({"item_key":item.key,"reason":reason}));
            continue;
        }
        if !adapter.time_left() {
            return Err("trial_budget".into());
        }
        let selection = route(std::slice::from_ref(&item));
        if !adapter.time_left() {
            return Err("trial_budget".into());
        }
        if let Some(reason) = selection
            .as_ref()
            .and_then(writer_order::Selection::trial_refusal)
        {
            skipped.push(json!({"item_key":item.key,"reason":reason,"trial_pick":true}));
            continue;
        }
        let mut reasons = reasons.to_vec();
        super::apply_writer_route(&mut reasons, selection.as_ref());
        if let Some(reason) = reasons.into_iter().next() {
            return Err(reason);
        }
        let mut facts = facts.clone();
        let writer = selection
            .as_ref()
            .and_then(|selection| selection.writer.as_ref());
        if writer.is_some() {
            facts.quota_remaining_percent = None;
        }
        let trial = json!({"items":[ready_item]});
        let decision = workflow::tick_with_writer(
            &trial,
            runs,
            &facts,
            &policy,
            &rules,
            &repo.to_string_lossy(),
            &reviews.to_string_lossy(),
            true,
            adapter,
            writer,
        );
        if decision["decision"] == "refused" || decision["error"] == true {
            skipped.clear();
        }
        return Ok((base, candidate, decision));
    }
    Err("no_eligible_item".into())
}
