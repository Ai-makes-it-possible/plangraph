//! Pin CI and review for each merge and use the newest landing for its install watch.
use super::*;
use crate::close_proof::WatchLanding;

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
        let mut newest: Option<WatchLanding<'_>> = None;
        let mut reviewed = true;
        for record in records {
            let step = &record.detail.landing;
            let landing = WatchLanding::read(record)?;
            let merge = landing.merge;
            if !record.common.repository.eq_ignore_ascii_case(&repository)
                || !source.ancestry(merge, main)?
            {
                return Err("landing is absent from current main".into());
            }
            if newest.map_or(Ok(true), |prior| landing.later_than(prior, source))? {
                newest = Some(landing);
            }
            let vote: Option<Receipt<Vote>> =
                chain_record::read(&p.state, &record.common.writer_run_id)
                    .map_err(|_| "vote record is unreadable")?;
            reviewed &= vote.as_ref().is_some_and(|vote| {
                same_batch(&record.common, &vote.common)
                    && super::super::vote::covers(source, &vote.detail, &step.reviewed_head)
            });
            p.checked_landings.push((record.clone(), vote));
            merges.entry(merge).or_default().push(
                step.merge_run_id
                    .as_deref()
                    .and_then(chain_record::github_run),
            );
        }
        let mut legacy_merges = Vec::new();
        let mut waiting_for_landing = false;
        if let Some(fallback) = fallback {
            for merge in &fallback.merges {
                if merges.contains_key(merge.as_str()) {
                    continue;
                }
                if !object_id(merge) || !source.contains(merge, main) {
                    return Err("merged head is absent from current main".into());
                }
                if let Some(latest) = newest {
                    waiting_for_landing |= !source.ancestry(merge, latest.merge)?;
                }
                legacy_merges.push(merge.as_str());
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
        let watch = if newest.is_some() {
            let recorded_watch = source.watch_seconds(
                merges
                    .keys()
                    .copied()
                    .filter(|merge| !legacy_merges.contains(merge)),
            )?;
            let legacy_watch = source.watch_seconds(legacy_merges)?;
            // Host-sync needs that older record to observe the same longer window.
            waiting_for_landing |= legacy_watch > recorded_watch;
            recorded_watch.max(legacy_watch)
        } else {
            0
        };
        if let Some(latest) = newest {
            p.landing = Some(latest.record.clone());
            p.install =
                chain_record::read_with_source(&p.state, &latest.record.common.writer_run_id)
                    .map_err(|_| "install journal is unreadable")?;
            if waiting_for_landing {
                // A partial migration cannot prove which activation should start the watch.
                p.details.push("waiting for the landing record".into());
            }
            self.live(
                p,
                item.key,
                (
                    &repository,
                    latest.merge,
                    latest.merged_at_ms,
                    (!waiting_for_landing).then_some(watch),
                ),
                source,
            )?;
        } else if let Some(merge) = merges.keys().next() {
            self.live(p, item.key, (&repository, merge, 0, None), source)?;
        }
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
                checked_runs.push((merge, green));
            }
            if representative.is_none() || newest.is_some_and(|latest| latest.merge == merge) {
                representative = merge_run;
            }
        }
        p.proofs.ci_run = representative.filter(|_| all_green);
        if let Ok(Some(plan)) = &p.plan {
            let (tests, missing) = source.tests(&repository, main, &checked_runs, plan, item);
            p.proofs
                .later_test_runs
                .extend(tests.iter().map(|test| test.run));
            p.proofs.tests = tests;
            p.details.extend(missing);
        }
        Ok(())
    }
}
