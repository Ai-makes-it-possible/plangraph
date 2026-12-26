//! GitHub and Keeper effects for one main-freeze pass.
use super::{fix_key, logs, Diagnosis, Effects, GhEffects, Github, Kind, Result, Task};

impl<G: Github, F: FnMut(&mut Task) -> Result<bool>, C: FnMut(&str) -> Result<bool>> Effects
    for GhEffects<'_, G, F, C>
{
    fn attempts(&mut self, run: u64) -> Result<(u32, bool)> {
        let latest = self.gh.value(&format!("actions/runs/{run}"))?["run_attempt"]
            .as_u64()
            .ok_or("run without attempt")? as u32;
        let info = self
            .gh
            .value(&format!("actions/runs/{run}/attempts/{latest}"))?;
        Ok((latest, info["status"] == "completed"))
    }
    fn latest_conclusion(&mut self, run: u64) -> Option<String> {
        let latest = self.attempts(run).ok()?.0;
        let info = self
            .gh
            .value(&format!("actions/runs/{run}/attempts/{latest}"))
            .ok()?;
        info["conclusion"].as_str().map(str::to_owned)
    }
    fn diagnose(&mut self, run: u64, attempt: u32) -> Diagnosis {
        let mut diagnosis =
            logs::diagnose_attempt(self.gh, run, attempt).unwrap_or_else(|_| Diagnosis {
                incomplete: true,
                ..Diagnosis::default()
            });
        diagnosis.baseline = self
            .gh
            .value(&format!("actions/runs/{run}"))
            .is_ok_and(|row| crate::ci_watch::main_coverage::baseline(&row, &self.repo));
        diagnosis
    }
    /// Share the scanner's reservation when it has already requested the failed-job rerun.
    fn request(&mut self, run: u64, kind: Kind) -> Result<()> {
        if kind == Kind::RerunFailed {
            let reruns: crate::ci_watch::Reruns =
                crate::ci_watch::read(&self.dir.join("reruns.json"))?;
            if reruns.runs.contains(&run) {
                return Ok(());
            }
        }
        let verb = match kind {
            Kind::RerunFailed => "rerun-failed",
            Kind::RerunAll => "rerun",
            Kind::Cancel => "cancel",
        };
        self.gh.run_verb(run, verb)
    }
    /// Reuse the scan incident for a full baseline when recovery needs a fix.
    fn fix_task_key(&self, run: u64, episode: u32, diagnosis: &Diagnosis) -> Result<String> {
        let tasks = crate::ci_watch::load_tasks(&self.dir.join("tasks.jsonl"))?;
        if let Some(task) = crate::ci_watch::main_coverage::for_run(&self.repo, run, &tasks) {
            return Ok(task.key.clone());
        }
        if diagnosis.baseline {
            return Ok(crate::ci_watch::main_coverage::key(&self.repo, run));
        }
        let (job, test) = fix_key::diagnosed_failure(diagnosis);
        let (key, existing) = fix_key::observed_key(&self.repo, "main", job, test, &tasks);
        if episode == 0 || existing {
            Ok(key)
        } else {
            Ok(format!("{key}-e{episode}"))
        }
    }
    /// Preserve a run-scoped baseline incident and otherwise deliver the ordinary fix task.
    fn fix_task(&mut self, run: u64, episode: u32, diagnosis: &Diagnosis) -> Result<String> {
        let (job, test) = fix_key::diagnosed_failure(diagnosis);
        let key = self.fix_task_key(run, episode, diagnosis)?;
        let task_path = self.dir.join("tasks.jsonl");
        let mut tasks = crate::ci_watch::load_tasks(&task_path)?;
        let old = tasks.get(&key).cloned();
        if let Some(old) = old
            .as_ref()
            .filter(|task| crate::ci_watch::main_coverage::belongs(&self.repo, task))
        {
            if old.keeper_defined {
                return Ok(key);
            }
            let mut output = Vec::new();
            crate::ci_watch::store_task(
                &task_path,
                &mut tasks,
                old.clone(),
                &mut self.define,
                &mut output,
            )?;
            output.into_iter().for_each(|line| println!("{line}"));
            return if tasks[&key].keeper_defined {
                Ok(key)
            } else {
                Err("keeper delivery pending".into())
            };
        }
        if diagnosis.baseline {
            // The scan owns first delivery, including flake classification and the newest-run cursor.
            return Err(format!("baseline incident pending scan for run {run}"));
        }
        let mut task = Task {
            key: key.clone(),
            head: "main".into(),
            pr: None,
            run_id: run,
            job: job.into(),
            test: test.into(),
            excerpt: format!("main is red; failing tests {:?}", diagnosis.tests),
            priority: 10,
            keeper_defined: old
                .as_ref()
                .is_some_and(|t| t.keeper_defined && t.run_id == run),
            keeper_key: old.as_ref().and_then(|t| t.keeper_key.clone()),
            sha: None,
            sightings: vec![],
        };
        fix_key::add_sighting(&mut task, old.as_ref());
        let mut output = Vec::new();
        output.extend(fix_key::sighting_line(&task, old.as_ref()));
        let pending = crate::ci_watch::store_task(
            &task_path,
            &mut tasks,
            task,
            &mut self.define,
            &mut output,
        )?;
        output.into_iter().for_each(|l| println!("{l}"));
        if pending {
            // Persisted locally; the keeper has not confirmed it, so the handler tries again next pass.
            return Err("keeper delivery pending".into());
        }
        Ok(key)
    }
    /// Retire the ordinary main fix after recovery.
    fn close_fix_task(&mut self, key: &str) -> Result<bool> {
        let tasks = crate::ci_watch::load_tasks(&self.dir.join("tasks.jsonl"))?;
        let task = tasks.get(key);
        if let Some(task) =
            task.filter(|task| crate::ci_watch::main_coverage::belongs(&self.repo, task))
        {
            let row = self.gh.value(&format!("actions/runs/{}", task.run_id))?;
            if !crate::ci_watch::main_coverage::baseline(&row, &self.repo)
                || !crate::ci_watch::main_coverage::verified_green(self.gh, &row)?
            {
                return Ok(false);
            }
        }
        let keeper_key = task
            .and_then(|t| t.keeper_key.clone())
            .unwrap_or_else(|| key.to_owned());
        let closed = (self.close)(&keeper_key)?;
        if closed {
            crate::ci_watch::update_tasks(&self.dir.join("tasks.jsonl"), |tasks| {
                tasks.remove(key);
            })?;
        }
        Ok(closed)
    }
}
