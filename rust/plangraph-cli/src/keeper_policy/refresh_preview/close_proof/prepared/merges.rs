//! Pin CI and review for each merge and use the newest landing for its install watch.
use super::*;

impl Catalog {
    /// Require proof of all merges found by the chain reader or the legacy Store reader.
    pub(super) fn prepare_merges(
        &self,
        p: &mut Prepared,
        item: &Item<'_>,
        source: &Source<'_>,
        main: &str,
        fallback: Option<&LegacyLanding>,
    ) -> Result<(), String> {
        if self.unreadable.contains(item.key) {
            return Err("landing record is unreadable".into());
        }
        let records = self.landings.get(item.key).map_or(&[][..], Vec::as_slice);
        if records.is_empty() {
            p.details.push("waiting for the landing record".into());
            if fallback.is_none() {
                return Ok(());
            }
        }
        let repository = github::repository(&source.git(&["remote", "get-url", "origin"])?)?;
        let mut merges = BTreeMap::<&str, Vec<Option<u64>>>::new();
        let mut newest: Option<(u64, &str, &Landing)> = None;
        let mut reviewed = true;
        for record in records {
            let step = &record.step.0;
            let merge = step
                .merge_commit
                .as_deref()
                .filter(|merge| object_id(merge) && source.contains(merge, main))
                .filter(|_| record.common.repository.eq_ignore_ascii_case(&repository))
                .ok_or("landing is absent from current main")?;
            let merged_at = step
                .merge_time
                .as_deref()
                .and_then(|stamp| DateTime::parse_from_rfc3339(stamp).ok())
                .and_then(|stamp| u64::try_from(stamp.timestamp_millis()).ok())
                .ok_or("merge time is unreadable")?;
            if newest.is_none_or(|(time, prior, landing)| {
                merged_at > time
                    || merged_at == time
                        && (merge != prior && source.contains(prior, merge)
                            || merge == prior && step.number > landing.step.0.number)
            }) {
                newest = Some((merged_at, merge, record));
            }
            let vote: Option<ChainRecord<Vote>> = optional(
                ChainRecord::read(&p.state, &record.common.writer_run_id),
                "vote record is unreadable",
            )?;
            reviewed &= vote.as_ref().is_some_and(|vote| {
                same_batch(&record.common, &vote.common)
                    && super::super::vote::covers(source, &vote.step, &step.reviewed_head)
            });
            p.checked_landings.push((record.clone(), vote));
            merges.entry(merge).or_default().push(step.merge_run_id);
        }
        let mut waiting_for_landing = false;
        if let Some(fallback) = fallback {
            for merge in &fallback.merges {
                if merges.contains_key(merge.as_str()) {
                    continue;
                }
                if !object_id(merge) || !source.contains(merge, main) {
                    return Err("merged head is absent from current main".into());
                }
                waiting_for_landing |=
                    newest.is_some_and(|(_, latest, _)| !source.contains(merge, latest));
                reviewed &= fallback.reviewed;
                merges.insert(merge, vec![None]);
            }
        }
        if merges.is_empty() {
            return Ok(());
        }
        p.merge_commits
            .extend(merges.keys().map(|merge| (*merge).to_owned()));
        p.proofs.merged = true;
        p.proofs.reviewed = reviewed;
        p.proofs.review_required = p.row["review_tier"] != "none" || merges.len() > 1;
        p.proofs.merge_ci_required = true;
        let mut all_green = true;
        let mut representative = None;
        let mut checked_runs = Vec::new();
        for (merge, recorded_runs) in merges {
            // Duplicate landing records may attest the same commit for separate PRs.
            let mut merge_run = None;
            for recorded in recorded_runs {
                let green = source.merge_run(&repository, merge, recorded);
                all_green &= green.is_some();
                merge_run = green.or(merge_run);
            }
            if representative.is_none() || newest.is_some_and(|(_, latest, _)| latest == merge) {
                representative = merge_run;
            }
            checked_runs.push((merge, merge_run));
        }
        p.proofs.ci_run = representative.filter(|_| all_green);
        if let Ok(Some(plan)) = &p.plan {
            for (merge, run) in checked_runs {
                let (tests, _) = source.tests(&repository, (merge, main), run, plan, item);
                p.proofs
                    .later_test_runs
                    .extend(tests.iter().map(|test| test.run));
                p.proofs.tests.extend(tests);
            }
            for point in points(item.done) {
                if let Some(Check::Test(test)) = plan.check(point.words) {
                    if p.proofs.test_run(point.words, plan, test).is_none() {
                        p.details.push(format!(
                            "check {} in {} has no passing report from a merge or later main",
                            test.name, test.file
                        ));
                    }
                }
            }
        }
        let Some((merged_at, merge, landing)) = newest else {
            let merge = p
                .merge_commits
                .iter()
                .next()
                .cloned()
                .ok_or("merge commit unavailable")?;
            return self.live(p, item.key, (&repository, &merge, 0, 0), source);
        };
        p.landing = Some(landing.clone());
        if waiting_for_landing {
            // A partial migration cannot prove which activation should start the watch.
            p.details.push("waiting for the landing record".into());
            return self.live(p, item.key, (&repository, merge, 0, 0), source);
        }
        p.install = optional(
            ChainRecord::read(&p.state, &landing.common.writer_run_id),
            "install journal is unreadable",
        )?;
        let changed = source.git(&[
            "diff",
            "--name-only",
            "--no-renames",
            &format!("{merge}^"),
            merge,
            "--",
        ])?;
        self.live(
            p,
            item.key,
            (&repository, merge, merged_at, watch_seconds(&changed)),
            source,
        )
    }
}
