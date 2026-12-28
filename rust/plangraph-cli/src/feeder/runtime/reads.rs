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
    let picking = o.trial_pick;
    if named.is_some() {
        policy.batch_max_items = 1;
    }
    let snapshot = if named.is_some() {
        keeper.call("snapshot?fmt=json", None)?
    } else {
        snapshot
    };
    let inventory = selection::Prerequisites::read(&snapshot)?;
    if let Some(pick) = named {
        pick.validate(&o.repo, &inventory)?;
        let items = ready["items"].as_array_mut().expect("validated items");
        items.retain(|row| pick.keys().any(|key| row["key"] == key));
        for row in items {
            row["files"] = pick.input.card["files"].clone();
        }
        if !pick.matches_ready(&ready, &inventory) {
            return Err("item_changed".into());
        }
    }
    let parked = inventory.filter(&mut ready, "plangraph");
    let (admitted, mut skipped) = if named.is_some() {
        (ready.clone(), Vec::new())
    } else {
        super::with_spec_write_sets(&ready, &o.repo)
    };
    let eligible = picking.then(|| {
        admitted["items"]
            .as_array()
            .expect("validated items")
            .iter()
            .filter_map(
                |row| match picks::eligible_item(&o.repo, &inventory, row, &row["files"]) {
                    Ok((item, _)) => Some(item.key),
                    Err(reason) => {
                        skipped
                            .push(json!({"item_key":row["key"],"reason":reason,"trial_pick":true}));
                        None
                    }
                },
            )
            .collect::<BTreeSet<_>>()
    });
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
        eligible.as_ref(),
    )?;
    if !parked.is_empty() {
        let mut all = row["parked"].as_array().cloned().unwrap_or_default();
        all.extend(parked);
        row["parked"] = json!(all);
    }
    if picking {
        let trial = row
            .as_object_mut()
            .expect("decision object")
            .remove("trial");
        let proposal = trial.as_ref().unwrap_or(&row);
        let spawner = places::spawner_state(env, home);
        let owner = Adapters {
            keeper: super::super::adapters::Keeper { env: &claiming },
            env: &claiming,
            repo: o.repo.clone(),
            state: state.into(),
            host: String::new(),
            gate: None,
        };
        let pick = picks::record(
            state,
            &spawner,
            &o.repo,
            (o.clock)(),
            &ready,
            &inventory,
            proposal,
            &owner,
        );
        let selected = pick
            .as_ref()
            .ok()
            .and_then(|pick| pick["items"][0].as_str());
        for key in eligible.as_ref().expect("trial eligibility") {
            if Some(key.as_str()) == selected
                || row["skipped"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|skip| skip["item_key"] == *key))
            {
                continue;
            }
            let reason = proposal["skipped"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|skip| skip["item_key"] == *key)
                .and_then(|skip| skip["reason"].as_str())
                .unwrap_or_else(|| {
                    if selected.is_some() {
                        "one_pick_per_tick"
                    } else if proposal["would_start"][0].is_object() {
                        "previous_pick_in_progress"
                    } else {
                        proposal["reason"].as_str().unwrap_or("no_eligible_item")
                    }
                });
            skipped.push(json!({"item_key":key,"reason":reason,"trial_pick":true}));
        }
        match pick {
            Ok(pick) => row["waiting_pick"] = pick,
            Err(error) => row["pick_state_error"] = json!(error),
        }
        // The timer journals stdout, so only the private pick retains the launch inputs.
        picks::omit_inputs(&mut row);
    }
    if !skipped.is_empty() {
        let mut all = row["skipped"].as_array().cloned().unwrap_or_default();
        all.extend(skipped);
        row["skipped"] = json!(all);
    }
    Ok(row)
}

/// Route bounded single-item candidates, skipping routes that cannot produce a named pick.
#[allow(clippy::too_many_arguments)]
pub(super) fn trial_proposal(
    eligible: &BTreeSet<String>,
    ready: &Value,
    runs: &[Run],
    facts: &HostFacts,
    policy: &Policy,
    rules: &Path,
    repo: &Path,
    reviews: &Path,
    adapter: &mut impl Launch,
    route: impl Fn(&[Task]) -> Option<writer_order::Selection>,
    mut reasons: Vec<String>,
) -> Result<Value, String> {
    let mut trial = ready.clone();
    trial["items"]
        .as_array_mut()
        .expect("validated items")
        .retain(|item| {
            item["key"]
                .as_str()
                .is_some_and(|key| eligible.contains(key))
        });
    let limit = policy.batch_max_items.min(MAX_BATCH_ITEMS);
    let mut policy = policy.clone();
    policy.batch_max_items = 1;
    policy.one_start = true;
    policy.pick_input = true;
    policy.trial_pick = true;
    let mut skipped = Vec::new();
    specs::filter_postgres(
        trial["items"].as_array_mut().expect("validated items"),
        &mut skipped,
        repo,
        &facts.host,
    );
    let mut chosen = None;
    if reasons.iter().all(|reason| reason == "provider_quota") {
        for item in selection::eligible(&trial, runs)
            .unwrap_or_default()
            .into_iter()
            .take(limit)
        {
            if !adapter.time_left() {
                reasons.push("tick_budget".into());
                break;
            }
            let selection = route(std::slice::from_ref(&item));
            super::apply_writer_route(&mut reasons, selection.as_ref());
            if let Some(reason) = selection
                .as_ref()
                .and_then(writer_order::Selection::trial_refusal)
            {
                skipped.push(json!({"item_key":item.key,"reason":reason,"trial_pick":true}));
                continue;
            }
            if reasons.is_empty() {
                chosen = Some((item.key, selection));
            }
            break;
        }
    }
    let Some((key, selection)) = chosen else {
        return Ok(
            json!({"reason":reasons.first().map_or("no_eligible_item", String::as_str),
            "skipped":skipped}),
        );
    };
    trial["items"]
        .as_array_mut()
        .expect("validated items")
        .retain(|row| row["key"] == key);
    let writer = selection
        .as_ref()
        .and_then(|selection| selection.writer.as_ref());
    let mut facts = facts.clone();
    if writer.is_some() {
        facts.quota_remaining_percent = None;
    }
    let rules = fs::read_to_string(rules).map_err(|_| "house rules unreadable")?;
    let mut row = workflow::tick_with_writer(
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
    if !skipped.is_empty() {
        skipped.extend(row["skipped"].as_array().cloned().unwrap_or_default());
        row["skipped"] = json!(skipped);
    }
    Ok(row)
}
