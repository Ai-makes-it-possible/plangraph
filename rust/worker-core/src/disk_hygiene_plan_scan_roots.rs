//! What each kind of discovery root contributes.
use super::*;

impl Layout<'_> {
    pub(super) fn scan_root(
        &self,
        root: &Root,
        facts: &Facts<'_>,
        report: &mut HygieneReport,
        found: &mut Found,
        permit: &mut impl FnMut() -> bool,
    ) -> io::Result<()> {
        let Found { items, sweep } = found;
        let idle = facts.now - IDLE_SCRATCH;
        match root {
            Root::Writers(root) => {
                site_roots::hand_writer_targets(
                    root,
                    &facts.policy,
                    report,
                    items,
                    permit,
                    facts.now,
                );
                sweep.extend(0..items.len());
            }
            Root::Worktrees => self.worktree_targets(facts, report, items, permit)?,
            Root::Targets {
                root,
                only_fast_checks,
            } => {
                self.root_targets(root, *only_fast_checks, facts, report, found, permit)?;
            }
            Root::BuildParent(path) => {
                let marked = crate::private_targets::is_preflight_target;
                let keep = |path: &Path, reason| report.keep_boundary(path.to_path_buf(), reason);
                items.extend(affected_scratch::discover(
                    path,
                    &facts.excluded,
                    permit,
                    idle,
                    marked,
                    keep,
                )?);
            }
            Root::SharedPools => self.pool_candidates(
                items,
                &mut report.summary,
                facts.now,
                permit,
                facts.mounted.iter().chain(facts.historical.iter()),
                facts.legacy_primary,
            )?,
            Root::NestedTargets => {
                self.nested_targets(facts.mounted.iter(), items, sweep, facts.now, permit)?
            }
            Root::Shm(_) => self.shm_runs(items, sweep, facts.now, permit)?,
        }
        Ok(())
    }

    /// Cargo and tool caches of the repository's registered worktrees under the cleanup roots.
    fn worktree_targets(
        &self,
        facts: &Facts<'_>,
        report: &mut HygieneReport,
        found: &mut Vec<Candidate>,
        permit: &mut impl FnMut() -> bool,
    ) -> io::Result<()> {
        let room = || facts.end.saturating_duration_since((facts.clock)());
        let main_idle = facts.now - crate::main_target::IDLE_AFTER;
        let legacy = facts.now - idle_targets::IDLE_AFTER;
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        let trees = match crate::disk_hygiene::fast_worktrees::registered(self.repo, room()) {
            Ok(trees) => trees,
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                facts.cut.set(true);
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        for (tree, locked, detached) in trees {
            if !permit() {
                report.keep_boundary(tree, "discovery_budget");
                break;
            }
            let main = tree == self.repo;
            let root = self
                .roots
                .iter()
                .find(|root| tree != **root && tree.starts_with(root));
            let Some(boundary) = root.or(main.then_some(&tree)) else {
                continue;
            };
            if let Some(meta) = tree.metadata().ok().filter(|meta| meta.uid() == uid) {
                facts.owned_worktree_devices.borrow_mut().insert(meta.dev());
            }
            if facts.protected_repo || facts.policy.protects_path(&tree) {
                report.keep_boundary(tree, "protected_project");
                continue;
            }
            let target = tree.join("rust/target");
            if target.symlink_metadata().is_ok() {
                let age = if main {
                    main_idle
                } else {
                    facts.now - IDLE_SCRATCH
                };
                let mut item = Candidate::new(target, tree.clone(), age)?;
                item.maintenance = main;
                if !main {
                    item.scope = tree.clone();
                }
                if locked {
                    report.keep_boundary(item.path, "unsafe");
                } else {
                    found.push(item);
                }
            }
            if !main && !locked && !(detached && tree.to_string_lossy().ends_with("-fast")) {
                let listing =
                    match crate::disk_hygiene::fast_worktrees::ignored_caches(&tree, room()) {
                        Ok(listing) => listing,
                        Err(error) => {
                            if error.kind() == io::ErrorKind::TimedOut {
                                facts.cut.set(true);
                            }
                            report.keep_boundary(tree, "probe_unavailable");
                            continue;
                        }
                    };
                for target in listing {
                    if !permit() {
                        report.keep_boundary(tree.clone(), "discovery_budget");
                        break;
                    }
                    let mut item = Candidate::new(target, boundary.clone(), legacy)?;
                    item.scope = tree.clone();
                    found.push(item);
                }
            }
        }
        Ok(())
    }

    /// Cargo targets and disposable scratch below one scratch, cache or legacy root.
    fn root_targets(
        &self,
        root: &PathBuf,
        only_fast_checks: bool,
        facts: &Facts<'_>,
        report: &mut HygieneReport,
        found: &mut Found,
        permit: &mut impl FnMut() -> bool,
    ) -> io::Result<()> {
        let Found {
            items: found,
            sweep,
        } = found;
        let now = facts.now;
        let idle = now - IDLE_SCRATCH;
        let legacy = now - idle_targets::IDLE_AFTER;
        let excluded = &facts.excluded;
        let Ok(boundary) = root.canonicalize() else {
            return Ok(());
        };
        if only_fast_checks && facts.cache.canonicalize().ok().as_ref() == Some(&boundary) {
            return Ok(());
        }
        let scratch = !only_fast_checks && self.scratch.contains(root);
        let fast_check_cache = only_fast_checks || *root == facts.cache;
        let legacy_scan = only_fast_checks.then(|| boundary.join("plangraph"));
        let mut boundary_kept = false;
        let mut keep = |path: &Path, reason| {
            if reason == "vanished" && legacy_scan.as_deref() == Some(path) {
                return;
            }
            if path == boundary && std::mem::replace(&mut boundary_kept, true) {
                return;
            }
            if reason != "unrecognized"
                || (scratch
                    && !affected_scratch::is_run(path)
                    && site_roots::scratch_age(path).is_none())
            {
                report.keep_boundary(path.to_path_buf(), reason);
            }
        };
        if scratch {
            found.extend(affected_scratch::discover(
                &boundary,
                excluded,
                permit,
                idle,
                affected_scratch::has_lease,
                &mut keep,
            )?);
        }
        let (mut targets, complete) = if let Some(legacy_scan) = &legacy_scan {
            idle_targets::targets_in(legacy_scan, 1, excluded, &mut *permit, keep)?
        } else {
            idle_targets::targets_in(&boundary, 2, excluded, &mut *permit, keep)?
        };
        for target in facts
            .initial
            .into_iter()
            .flat_map(|inventory| inventory.cargo_targets())
            .take_while(|_| permit())
        {
            if target.starts_with(&boundary)
                && !excluded.iter().any(|root| target.starts_with(root))
                && target.canonicalize().ok().as_deref() == Some(target)
                && crate::private_targets::owned(target).unwrap_or(false)
                && crate::private_targets::cargo_target(target)
            {
                targets.push(target.to_path_buf());
            }
        }
        if !complete {
            report.keep_boundary(boundary.clone(), "discovery_budget");
        }
        for target in targets {
            if scratch
                && target
                    .strip_prefix(&boundary)
                    .ok()
                    .and_then(|relative| relative.iter().next())
                    .is_some_and(|name| affected_scratch::is_run(Path::new(name)))
            {
                continue;
            }
            let fast_check =
                fast_check_cache && idle_targets::is_legacy_fast_check(&target, &boundary);
            if only_fast_checks && !fast_check {
                continue;
            }
            if scratch && target == boundary.join(LEGACY_REVIEW_TARGET) {
                let start = found.len();
                let group = vec![target.clone()].into();
                let cap = crate::shared_target::PoolCap(self.cap, self.cap, group);
                let nested = Some(nested_dirs(&target).into());
                capped_artifacts(&target, &boundary, cap, nested, now, found, permit)?;
                for item in &mut found[start..] {
                    item.review_order = Some(usize::MAX);
                }
                self.nested_below(std::iter::once(&target), found, sweep, now, permit)?;
                continue;
            }
            let historical = fast_check
                || facts
                    .legacy_roots
                    .iter()
                    .any(|root| target.starts_with(root));
            let age = if historical { legacy } else { idle };
            let parent = boundary
                .parent()
                .filter(|_| target == boundary)
                .unwrap_or(&boundary);
            let mut item = Candidate::new(target, parent.to_path_buf(), age)?;
            item.maintenance = historical;
            found.push(item);
        }
        if scratch {
            sweep.extend((0..found.len()).filter(|&index| found[index].cap.is_none()));
            site_roots::legacy_scratch(&boundary, excluded, report, found, permit, now)?;
        }
        Ok(())
    }
}
