use super::*;
use crate::wait_ci::verified_non_test_run;

mod jobs;
mod targets;
use targets::{targets_of, Head};

/// One pass: the sweep first, so an item of an old head is cancelled before the scan files the same
/// failing test on the moved head, then the scan.
#[allow(clippy::too_many_arguments)]
pub(super) fn scan_and_sweep(
    gh: &mut impl Github,
    repo: &str,
    dir: &Path,
    flakes: &BTreeMap<String, String>,
    dry: bool,
    define: impl FnMut(&mut Task) -> Result<bool>,
    owner: impl FnMut(&mut Task) -> Result<bool>,
    mut cancel: impl FnMut(&str, Option<&str>) -> Result<keeper::Cancellation>,
) -> Result<Vec<String>> {
    let mut rows = sweep::sweep(gh, dir, dry, &mut cancel)?;
    rows.extend(scan_with_owner(
        gh,
        repo,
        dir,
        flakes,
        dry,
        define,
        owner,
        |key| sweep::close_main(dir, key, &mut cancel),
    )?);
    Ok(rows)
}

/// The scan of a repository without landing trains' owner delivery.
#[cfg(test)]
pub(super) fn scan(
    gh: &mut impl Github,
    repo: &str,
    dir: &Path,
    flakes: &BTreeMap<String, String>,
    dry: bool,
    define: impl FnMut(&mut Task) -> Result<bool>,
) -> Result<Vec<String>> {
    scan_with_owner(
        gh,
        repo,
        dir,
        flakes,
        dry,
        define,
        |_| Ok(false),
        |_| Ok(false),
    )
}

/// `owner` hears the failures of landing trains (true when a recorded batch took it); `define` files
/// the fix items of main and records other live pull request failures locally.
#[allow(clippy::too_many_arguments)]
fn scan_with_owner(
    gh: &mut impl Github,
    repo: &str,
    dir: &Path,
    flakes: &BTreeMap<String, String>,
    dry: bool,
    mut define: impl FnMut(&mut Task) -> Result<bool>,
    mut owner: impl FnMut(&mut Task) -> Result<bool>,
    mut close: impl FnMut(&str) -> Result<bool>,
) -> Result<Vec<String>> {
    // Dry runs do not create even a lock file or directory.
    let _lock = if dry {
        None
    } else {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        Some(atomic::lock(&dir.join("scan")).map_err(|e| e.to_string())?)
    };
    let task_path = dir.join("tasks.jsonl");
    let mut tasks = load_tasks(&task_path)?;
    let mut reruns: Reruns = read(&dir.join("reruns.json"))?;
    let prs = gh.pages("pulls?state=open&per_page=100", None)?;
    let mut heads = BTreeMap::new();
    for pr in prs {
        // A draft and a CI probe belong to their own writer; a landing train reaches only its recorded
        // owner. Neither gets a fix lane.
        let lane = sweep::lane(&pr);
        if lane == sweep::Lane::None {
            continue;
        }
        let sha = text(&pr["head"], "sha")?.to_owned();
        // One commit can head several pull requests (a train and an ordinary one): each keeps its entry.
        let branch = pr["head"]["ref"].as_str().unwrap_or_default().to_owned();
        let source = pr["head"]["repo"]["full_name"].as_str().map(str::to_owned);
        heads.entry(sha).or_insert_with(Vec::new).push(Head {
            pr: number(&pr, "number")?,
            owner_only: lane == sweep::Lane::Owner,
            branch,
            source,
        });
    }
    let workflow = "actions/workflows/tests.yml/runs?status=completed&per_page=100";
    // Only the newest completed run per head/event is used and GitHub lists
    // newest first, so one page per query bounds API use regardless of history.
    let mut runs = gh.page(&format!("{workflow}&branch=main"), Some("workflow_runs"))?;
    for sha in heads.keys() {
        runs.extend(gh.page(&format!("{workflow}&head_sha={sha}"), Some("workflow_runs"))?);
    }
    // GitHub returns newest first, but sorting also makes fixtures/order changes safe.
    runs.sort_by_key(|r| std::cmp::Reverse(r["id"].as_u64().unwrap_or(0)));
    let mut seen = BTreeSet::new();
    let (mut output, mut new_flake_lessons) = (Vec::new(), BTreeSet::new());
    let mut artifact_runs = BTreeMap::new();
    for run in runs {
        let baseline = super::main_coverage::baseline(&run, repo);
        let sha = text(&run, "head_sha")?;
        let event = text(&run, "event")?;
        let targets = targets_of(&run, sha, event, &heads);
        if targets.is_empty() {
            continue;
        }
        let run_id = number(&run, "id")?;
        for (pr, owner_only) in targets {
            let head = match pr {
                Some(pr) => format!("pr-{pr}"),
                None => "main".to_owned(),
            };
            let event = if baseline { "full-baseline" } else { event };
            let selection = format!("{repo}/{head}/{event}");
            // Our rerun temporarily disappears from the completed-only response.
            // Never walk backwards into older failures while that attempt runs.
            let observed = (head.clone(), event.to_owned());
            if reruns.newest.get(&selection).is_some_and(|id| *id > run_id)
                || seen.contains(&observed)
            {
                continue;
            }
            match verified_non_test_run(
                run_id,
                run["run_attempt"].as_u64(),
                &run["event"],
                &run["display_title"],
                |endpoint| gh.value(endpoint),
            ) {
                Ok(true) => break,
                Ok(false) => {
                    seen.insert(observed);
                }
                Err(error) => {
                    // Hold this head's cursor without delaying checks for other refs.
                    seen.insert(observed);
                    output.push(format!(
                        "ci-watch unconfirmed run={run_id} head={head}: {error}"
                    ));
                    continue;
                }
            }
            if baseline && !failed(&run) {
                match super::main_coverage::verified_green(gh, &run) {
                    Ok(true) => {
                        super::main_coverage::close_recovered(
                            gh,
                            repo,
                            &run,
                            &task_path,
                            &mut tasks,
                            dry,
                            &mut close,
                            &mut output,
                        )?;
                    }
                    Ok(false) => {
                        seen.remove(&(head.clone(), event.to_owned()));
                        continue;
                    }
                    Err(error) => {
                        output.push(format!(
                            "baseline coverage pending: run {run_id}: {}",
                            logs::scrub(&error)
                        ));
                        continue;
                    }
                }
            }
            if !dry && reruns.newest.get(&selection) != Some(&run_id) {
                reruns.newest.insert(selection, run_id);
                save(&dir.join("reruns.json"), &reruns)?;
            }
            if !failed(&run) {
                if !dry {
                    if let Err(error) = super::timing::observe(gh, repo, dir, &run) {
                        output.push(format!("ci-watch timing run={run_id}: {error}"));
                    }
                }
                continue;
            }
            let corroborated = match artifact_runs.entry((run_id, run["run_attempt"].as_u64())) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(flake_artifact::observe(
                        gh,
                        repo,
                        dir,
                        dry,
                        &run,
                        &mut output,
                        &mut new_flake_lessons,
                    )?)
                }
            };
            let Some((failures, rust_regressions)) = jobs::read_failures(
                gh,
                &run,
                baseline,
                owner_only,
                dry,
                corroborated,
                &mut output,
            )?
            else {
                continue;
            };
            let known: BTreeSet<_> = failures
                .iter()
                .filter_map(|(_, test, _)| flakes.get(test).cloned())
                .collect();
            let attempt = run["run_attempt"].as_u64().unwrap_or(1);
            let reserved = reruns.runs.contains(&run_id);
            let attempted = attempt > 1 || reserved;
            let mut rerun_failed = false;
            // A reserved request can still appear as the first completed attempt until GitHub starts it.
            if !known.is_empty() && (!baseline || !reserved || attempt > 1) {
                let action = if attempted {
                    "recurrence"
                } else {
                    "rerun failed jobs"
                };
                let sighting = format!(
                    "{run_id}:{}:{action}",
                    run["run_attempt"].as_u64().unwrap_or(1)
                );
                let new_sighting = !reruns.sightings.contains(&sighting);
                if new_sighting {
                    output.push(format!(
                        "{action}: {head} run {run_id} {}",
                        known.iter().cloned().collect::<Vec<_>>().join(", ")
                    ));
                }
                if !dry {
                    // Reserve before requesting: a lost response must not cause another rerun.
                    if !attempted {
                        reruns.runs.insert(run_id);
                        save(&dir.join("reruns.json"), &reruns)?;
                        if gh.rerun(run_id).is_err() {
                            rerun_failed = true;
                            output.push(format!(
                                "rerun request failed: {head} run {run_id}; creating fix tasks"
                            ));
                        }
                    }
                    if new_sighting {
                        let line = serde_json::json!({"run_id":run_id,"head":head,"action":action,"keepers":known,"at":chrono::Utc::now().to_rfc3339()});
                        super::recurrence::record(dir, &line, None)?;
                        reruns.sightings.insert(sighting);
                        save(&dir.join("reruns.json"), &reruns)?;
                    }
                }
            }
            if let Some(pr) = pr.filter(|_| owner_only && !dry) {
                let observations = reruns.train_failures.entry(repo.to_owned()).or_default();
                let mut changed = false;
                for selector in rust_regressions
                    .iter()
                    .chain(failures.iter().map(|(_, test, _)| test))
                {
                    changed |= super::train_reds::note(observations, pr, selector);
                }
                if changed {
                    save(&dir.join("reruns.json"), &reruns)?;
                }
            }
            if baseline {
                if failures
                    .iter()
                    .any(|(_, test, _)| attempt > 1 || rerun_failed || !flakes.contains_key(test))
                {
                    let mut diagnosis = main_freeze::Diagnosis::default();
                    for (job, test, _) in failures {
                        if test == fix_key::JOB_FAILURE {
                            diagnosis.jobs_without_tests.push(job);
                        } else {
                            diagnosis.tests.push(test);
                        }
                    }
                    super::main_coverage::record(
                        repo,
                        &run,
                        diagnosis,
                        &task_path,
                        &mut tasks,
                        dry,
                        &mut define,
                        &mut output,
                    )?;
                }
                continue;
            }
            for (job, test, excerpt) in failures {
                if !attempted && !rerun_failed && flakes.contains_key(&test) {
                    continue;
                }
                let key = if owner_only {
                    // The batch owner route does not create Keeper fix tasks.
                    fix_key::fix_key(repo, &head, &test)
                } else {
                    fix_key::observed_key(repo, &head, &job, &test, &tasks).0
                };
                if owner_only {
                    let mut task = Task {
                        key: key.clone(),
                        head: head.clone(),
                        pr,
                        run_id,
                        job,
                        test,
                        excerpt,
                        priority: 10,
                        keeper_defined: false,
                        keeper_key: None,
                        sha: Some(sha.to_owned()),
                        sightings: vec![],
                    };
                    if dry {
                        output.push(format!("would route train failure: {key}"));
                    } else {
                        match owner(&mut task) {
                            Ok(true) => {
                                output.push(format!("routed train failure to its batch: {key}"))
                            }
                            Ok(false) => {
                                output.push(format!("train failure has no recorded batch: {key}"))
                            }
                            Err(error) => output.push(format!(
                                "keeper delivery pending: {key}: {}",
                                logs::scrub(&error)
                            )),
                        }
                    }
                    continue;
                }
                // The sweep could not cancel the item of an older head (keeper down): keep that row, and
                // its keeper lane, for the next pass instead of reusing the lane for the new head. A row
                // that never stored its head counts as moved when it was filed by another run.
                if let Some(old) = tasks.get(&key) {
                    let moved = match &old.sha {
                        Some(then) => then != sha,
                        None => old.run_id != run_id,
                    };
                    if !dry && pr.is_some() && moved {
                        output.push(format!("cancel pending: {key}"));
                        continue;
                    }
                }
                let old = tasks.get(&key);
                let mut task = Task {
                    key: key.clone(),
                    head: head.clone(),
                    pr,
                    run_id,
                    job,
                    test,
                    excerpt,
                    priority: if pr.is_some() { 0 } else { 10 },
                    keeper_defined: old.is_some_and(|t| t.keeper_defined && t.run_id == run_id),
                    keeper_key: old.and_then(|t| t.keeper_key.clone()),
                    sha: Some(sha.to_owned()),
                    sightings: vec![],
                };
                fix_key::add_sighting(&mut task, old);
                output.push(fix_key::task_output(&task, old, dry)?);
                if !dry {
                    store_task(&task_path, &mut tasks, task, &mut define, &mut output)?;
                }
            }
        }
    }
    Ok(output)
}
