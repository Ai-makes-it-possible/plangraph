//! Candidate discovery and bounded ranking measurements for disk hygiene.
use super::*;
use crate::{
    affected_scratch,
    cargo_cache::ExclusiveLease,
    cargo_pool_trim::{remove_guarded_until, stamp},
    disk_hygiene::Device,
    idle_targets,
    sweep_runs::RunIndex,
};
use std::{os::unix::fs::MetadataExt, time::SystemTime};
#[path = "disk_hygiene_devices.rs"]
mod devices;
pub use devices::StatedThresholds;
#[path = "disk_hygiene_shm.rs"]
mod shm;
#[path = "disk_hygiene_plan_site_roots.rs"]
mod site_roots;
use shm::pytest_run;
pub struct Layout<'a> {
    pub repo: &'a Path,
    pub roots: &'a [PathBuf],
    pub scratch: &'a [PathBuf],
    pub shared: &'a [PathBuf],
    pub home: &'a Path,
    pub cache: Option<&'a Path>,
    /// Where pytest makes `pg<pid>-*` run dirs (`/dev/shm`).
    pub shm: Option<&'a Path>,
    pub cap: u64,
}

impl Layout<'_> {
    /// Resolve the configured cache parent for legacy Plangraph targets.
    pub fn cache_parent(home: &Path, explicit: Option<&Path>) -> PathBuf {
        explicit
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".cache"))
    }

    pub fn discover(
        &self,
        report: &mut HygieneReport,
        budget: &Budget<'_>,
        thresholds: impl Into<StatedThresholds>,
        sample: impl Fn(&Path) -> io::Result<crate::disk_runtime::DiskSpace>,
        initial: Option<&super::super::HygieneInventory>,
    ) -> io::Result<Vec<Candidate>> {
        self.discover_with_build_mounts(
            report,
            budget,
            thresholds,
            sample,
            initial,
            (&[], &[]),
            self.shared.first().map(PathBuf::as_path),
            None,
            &[],
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    /// Find eligible units, sampling each device including empty configured cleanup roots.
    pub fn discover_with_build_mounts(
        &self,
        report: &mut HygieneReport,
        budget: &Budget<'_>,
        thresholds: impl Into<StatedThresholds>,
        sample: impl Fn(&Path) -> io::Result<crate::disk_runtime::DiskSpace>,
        initial: Option<&super::super::HygieneInventory>,
        build_inventory: (
            &[crate::cargo_build_target::BuildRoot],
            &[crate::cargo_build_target::Sample],
        ),
        legacy_primary: Option<&Path>,
        state: Option<&Path>,
        hand_writer_roots: &[PathBuf],
        pressure_targets: Option<&mut crate::disk_hygiene_drive::Targets>,
    ) -> io::Result<Vec<Candidate>> {
        let clock = budget.clock;
        let tick = clock();
        let end = budget.start + budget.rank_for;
        let mut left = budget.discovery_entries;
        let mut permit = || {
            let room = left != 0 && clock() < end;
            left = left.saturating_sub(1);
            room
        };
        let now = SystemTime::now();
        let idle = now - IDLE_SCRATCH;
        let main_idle = now - crate::main_target::IDLE_AFTER;
        let legacy = now - idle_targets::IDLE_AFTER;
        let mut found = vec![];
        let mut owned_worktree_devices = std::collections::BTreeSet::new();
        let mut sweep = vec![];
        let mut review_targets = Vec::new();
        let policy = crate::cleanup_policy::Policy::load()?;
        let (builds, skipped) = build_inventory;
        let unavailable_mounts: Vec<_> = crate::work_disks::configured_mounts()
            .into_iter()
            .chain(skipped.iter().map(|row| row.mount.clone()))
            .filter(|mount| hand_writer_roots.iter().any(|root| root.starts_with(mount)))
            .filter(|mount| crate::disk_pressure::validate_work_mount(mount).is_err())
            .collect();
        let mut writer_roots = site_roots::hand_writer_targets(
            hand_writer_roots,
            &unavailable_mounts,
            &policy,
            report,
            &mut found,
            &mut permit,
            now,
            end,
        );
        // Review clones of every configured workspace count like hand-writer clones.
        let reviews = site_roots::extra_review_roots(
            self.roots,
            hand_writer_roots,
            &policy,
            report,
            &mut permit,
        );
        writer_roots.extend(site_roots::hand_writer_targets(
            &reviews,
            &unavailable_mounts,
            &policy,
            report,
            &mut found,
            &mut permit,
            now,
            end,
        ));
        // Listed first: the identity read may use up what is left of the stage.
        let trees = match super::super::fast_worktrees::registered(self.repo, end) {
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                report.keep_boundary(self.repo.to_path_buf(), "run_budget");
                report.budget_exhausted = true;
                Vec::new()
            }
            listed => listed?,
        };
        // A read that runs out of time keeps this repository's trees; the pass goes on.
        let repo_kept = match policy.protects_repo_until(self.repo, Some(end)) {
            Ok(protected) => protected.then_some("protected_project"),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                report.budget_exhausted = true;
                Some("run_budget")
            }
            Err(error) => return Err(error),
        };
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        for (tree, locked, detached) in trees {
            // The limits come first, also for a repository that is kept whole.
            if !permit() {
                report.keep_boundary(tree, repo_kept.unwrap_or("discovery_budget"));
                break;
            }
            if crate::automatic_reap::overlaps_hand_writer_root(&tree, hand_writer_roots) {
                continue;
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
                owned_worktree_devices.insert(meta.dev());
            }
            let named = || policy.protects_path(&tree).then_some("protected_project");
            if let Some(reason) = repo_kept.or_else(named) {
                report.keep_boundary(tree, reason);
                continue;
            }
            let target = tree.join("rust/target");
            if target.symlink_metadata().is_ok() {
                let age = if main { main_idle } else { idle };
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
                let listing = match super::super::fast_worktrees::ignored_caches(&tree, end) {
                    Ok(listing) => listing,
                    Err(error) => {
                        let late = error.kind() == io::ErrorKind::TimedOut;
                        report.budget_exhausted |= late;
                        let reasons = ["probe_unavailable", "run_budget"];
                        report.keep_boundary(tree, reasons[usize::from(late)]);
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
        let build_paths = builds.iter().map(|row| row.primary.clone());
        let default = crate::cargo_cache::default_shared_target(self.home);
        // A displaced default can still have pool slots after the primary was removed.
        // Leave paths on configured mounts to the mount inventory and reject a symlink leaf.
        let historical = !builds
            .iter()
            .map(|row| &row.mount)
            .chain(skipped.iter().map(|row| &row.mount))
            .filter(|path| path.is_absolute() && path.parent().is_some())
            .any(|mount| crate::cargo_cache::under_roots(&default, &[mount]))
            && match default.symlink_metadata() {
                Ok(meta) => meta.is_dir(),
                Err(error) => error.kind() == io::ErrorKind::NotFound,
            };
        let historical = historical.then_some(default);
        let all_shared: Vec<_> = self
            .shared
            .iter()
            .cloned()
            .chain(build_paths)
            .chain(historical.iter().cloned())
            .collect();
        let mut excluded = crate::cargo_pool::hygiene_exclusions(&all_shared, self.home);
        excluded.extend(
            hand_writer_roots
                .iter()
                .filter(|root| root.is_absolute() && root.parent().is_some())
                .cloned(),
        );
        let unavailable = skipped.iter().map(|row| &row.mount).chain(
            builds
                .iter()
                .filter(|row| !row.writable)
                .map(|row| &row.mount),
        );
        excluded.extend(
            unavailable
                .filter(|path| path.is_absolute() && path.parent().is_some())
                .cloned(),
        );
        let cache = Self::cache_parent(self.home, self.cache);
        let configured_boundary = cache.canonicalize().ok();
        let legacy_cache = self.home.join(".cache");
        let legacy_roots =
            idle_targets::LEGACY_CONTAINERS.map(|path| self.home.join(path).canonicalize().ok());
        let legacy_roots = legacy_roots.iter().flatten();
        for (root, only_fast_checks) in self
            .scratch
            .iter()
            .chain([&cache])
            .chain(legacy_roots.clone())
            .map(|root| (root, false))
            .chain([(&legacy_cache, true)])
        {
            let Ok(boundary) = root.canonicalize() else {
                continue;
            };
            if only_fast_checks && configured_boundary.as_ref() == Some(&boundary) {
                continue;
            }
            let scratch = !only_fast_checks && self.scratch.contains(root);
            let fast_check_cache = only_fast_checks || root == &cache;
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
            let first = found.len();
            if scratch {
                found.extend(affected_scratch::discover(
                    &boundary,
                    &excluded,
                    &mut permit,
                    idle,
                    affected_scratch::has_lease,
                    &mut keep,
                )?);
            }
            let (mut targets, complete) = if let Some(legacy_scan) = &legacy_scan {
                idle_targets::targets_in(legacy_scan, 1, &excluded, &mut permit, keep)?
            } else {
                idle_targets::targets_in(&boundary, 2, &excluded, &mut permit, keep)?
            };
            for target in initial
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
            let mut pushed = std::collections::BTreeMap::new();
            if scratch {
                for (target, tree) in idle_targets::push_targets(&boundary, &excluded, &mut permit)
                {
                    targets.push(target.clone());
                    pushed.insert(target, tree);
                }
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
                    capped_artifacts(
                        &target,
                        &boundary,
                        cap,
                        nested,
                        now,
                        &mut found,
                        &mut permit,
                    )?;
                    for item in &mut found[start..] {
                        item.review_order = Some(usize::MAX);
                    }
                    review_targets.push(target);
                    continue;
                }
                let historical =
                    fast_check || legacy_roots.clone().any(|root| target.starts_with(root));
                let age = if historical { legacy } else { idle };
                let parent = boundary
                    .parent()
                    .filter(|_| target == boundary)
                    .unwrap_or(&boundary);
                let mut item = Candidate::new(target, parent.to_path_buf(), age)?;
                item.maintenance = historical;
                if (scratch || historical)
                    && !fast_check
                    && configured_boundary.as_ref() != Some(&boundary)
                {
                    item.stray_target = true;
                    if let Some(tree) = pushed.get(&item.path) {
                        item.scope = tree.clone();
                    }
                }
                found.push(item);
            }
            if scratch {
                sweep.extend((first..found.len()).filter(|&index| found[index].cap.is_none()));
                site_roots::legacy_scratch(
                    &boundary,
                    &excluded,
                    report,
                    &mut found,
                    &mut permit,
                    now,
                )?;
            }
        }
        let writable = builds.iter().filter(|row| row.writable);
        let mounted = writable.map(|row| &row.primary);
        let parent = self
            .shared
            .iter()
            .find(|root| Some(root.as_path()) == legacy_primary)
            .and_then(|root| root.parent());
        let mounted_parents = mounted.clone().filter_map(|root| root.parent());
        let parents = parent.into_iter().chain(mounted_parents);
        let mut visited = std::collections::HashSet::new();
        let paths = parents.filter_map(|root| root.canonicalize().ok());
        for path in paths.filter(|path| visited.insert(path.clone())) {
            let marked = crate::private_targets::is_preflight_target;
            let keep = |path: &Path, reason| report.keep_boundary(path.to_path_buf(), reason);
            found.extend(affected_scratch::discover(
                &path,
                &excluded,
                &mut permit,
                idle,
                marked,
                keep,
            )?);
        }
        self.pool_candidates(
            &mut found,
            &mut report.summary,
            now,
            &mut permit,
            mounted.clone().chain(historical.iter()),
            legacy_primary,
            pressure_targets,
        )?;
        self.nested_targets(
            review_targets.iter().chain(mounted),
            &mut found,
            &mut sweep,
            now,
            &mut permit,
        )?;
        self.shm_runs(&mut found, &mut sweep, now, &mut permit)?;
        for row in builds.iter().filter(|row| !row.writable) {
            report.keep_boundary(row.mount.clone(), "read_only");
        }
        self.sample_cleanup_devices(
            &found,
            owned_worktree_devices,
            builds,
            &writer_roots,
            state,
            report,
            thresholds.into(),
            sample,
        );
        let limits = crate::disk_pressure::Limits::configured();
        for item in found.iter_mut().filter(|item| {
            item.stray_target || (item.hand_writer && item.hand_writer_original.is_none())
        }) {
            let Some(device) = report.devices.get(&item.identity.0) else {
                continue;
            };
            let Some(free) = device.start_free_bytes else {
                continue;
            };
            if free >= device.cleanup_floor_bytes {
                item.cutoff = now - crate::disk_hygiene::HYGIENE_IDLE;
            } else if item.hand_writer && limits.as_ref().is_ok_and(|limits| limits.holds(free)) {
                item.cutoff = now - crate::automatic_reap::OUTPUT_HELD;
                item.hand_writer_short_age = true;
            }
        }
        sweep_idle(&mut found, &sweep, &report.devices, now);
        report
            .stage_durations
            .insert("discovery", clock().duration_since(tick).as_secs_f64());
        Ok(found)
    }

    /// Prove the candidate is still an eligible cache or scratch unit before removal.
    pub fn protection(
        &self,
        item: &Candidate,
        state: &Path,
        end: Instant,
    ) -> io::Result<Option<&'static str>> {
        self.protection_indexed(item, state, end, &RunIndex::default())
    }

    /// [`Layout::protection`] with the run listing that one pass shares while it ranks.
    pub fn protection_indexed(
        &self,
        item: &Candidate,
        state: &Path,
        end: Instant,
        runs: &RunIndex,
    ) -> io::Result<Option<&'static str>> {
        let policy = crate::cleanup_policy::Policy::load()?;
        if policy.protects_path(&item.path) {
            return Ok(Some("protected_project"));
        }
        if item.run_target {
            let id = item
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| io::Error::other("invalid run target name"))?;
            let owner =
                crate::sweep_runs::target_run_ownership_in(runs, state, id, Some(end), &policy)?;
            if owner.protected {
                return Ok(Some("protected_project"));
            }
            if owner.active {
                return Ok(Some("busy"));
            }
            match fs::symlink_metadata(crate::cargo_pool::lease_file_path(&item.scope)?) {
                Ok(_) => return Ok(Some("leased")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        if item.fixtures
            && !item.selector_scratch
            && !item.legacy_scratch
            && !pytest_run(&item.path, || Instant::now() < end)
        {
            return Ok(Some("unrecognized"));
        }
        if item.legacy_scratch && site_roots::scratch_age(&item.path).is_none() {
            return Ok(Some("unrecognized"));
        }
        if item.cap.is_some() {
            if crate::cargo_pool_trim::hygiene_slot_leased(&item.scope, state, item.lease_held)? {
                return Ok(Some("leased"));
            }
            return crate::main_target::hygiene_artifact(item, end);
        }
        if item.hand_writer {
            return Ok(site_roots::hand_writer_protection(item, end));
        }
        if item.path == item.boundary.join("rust/target") {
            if !crate::main_target::identified(&item.path) {
                return Ok(Some("unrecognized"));
            }
            if !crate::main_target::ignored_rust_target(&item.boundary, end)? {
                return Ok(Some("unsafe"));
            }
        } else if item.path.starts_with(&item.scope) && item.path != item.scope {
            let git = |args: &[&str]| crate::main_target::git_until(&item.scope, args, end);
            if !git(&[
                "status",
                "--porcelain=v1",
                "--untracked-files=all",
                "--",
                ".",
                ":(glob,exclude)**/*.plangraph-lock",
            ])?
            .is_empty()
            {
                return Ok(Some("unsafe"));
            }
            let rel = item
                .path
                .strip_prefix(&item.scope)
                .unwrap()
                .to_string_lossy();
            if !git(&["--literal-pathspecs", "ls-files", "--", &rel])?.is_empty()
                || !git(&["check-ignore", "--", &rel])?.ends_with(b"\n")
            {
                return Ok(Some("unsafe"));
            }
        }
        Ok(None)
    }

    /// Discover the same approved target roots for cap maintenance and drive pressure.
    #[allow(clippy::too_many_arguments)]
    fn pool_candidates<'a>(
        &self,
        found: &mut Vec<Candidate>,
        summary: &mut super::super::Report,
        now: SystemTime,
        permit: &mut impl FnMut() -> bool,
        mounted: impl Iterator<Item = &'a PathBuf>,
        legacy_primary: Option<&Path>,
        mut pressure_targets: Option<&mut crate::disk_hygiene_drive::Targets>,
    ) -> io::Result<()> {
        use crate::{
            cargo_pool::{pool_slot_sets, DEFAULT_POOL_SLOTS},
            cargo_pool_trim::trusted_slot,
            shared_target::PoolCap,
        };
        let fallback = legacy_primary
            .and_then(|path| crate::cargo_cache::review_fallback_primary(path, self.home));
        let shared = self.shared.iter().map(|path| {
            (
                path,
                if Some(path.as_path()) == legacy_primary {
                    2
                } else {
                    0
                },
            )
        });
        let review = fallback.iter().map(|path| (path, 1));
        let sources = shared.chain(review).chain(mounted.map(|path| (path, 2)));
        let mut pools: Vec<(PathBuf, u8)> = Vec::new();
        for (path, role) in sources {
            let path = crate::workspace_launch::resolved(path)
                .ok()
                .or_else(|| {
                    pressure_targets
                        .as_deref()?
                        .pending_shared_destination(path)
                })
                .unwrap_or_else(|| path.to_path_buf());
            if let Some((_, stored)) = pools.iter_mut().find(|(known, _)| known == &path) {
                *stored = (*stored).max(role);
            } else {
                pools.push((path, role));
            }
        }
        for (primary, role) in &pools {
            if let Some(targets) = pressure_targets.as_deref_mut() {
                targets.recover_from_pool(primary, *role != 0, *role == 1, summary);
            }
            let (mut ordinary, review) = if *role != 0 {
                pool_slot_sets(primary, summary)
            } else {
                (vec![primary.clone()], vec![])
            };
            let count = ordinary.len() as u64;
            if *role == 1 {
                ordinary.clear();
            }
            for (slots, count) in [(ordinary, count), (review, DEFAULT_POOL_SLOTS as u64)] {
                let group: std::sync::Arc<[PathBuf]> = slots.into();
                let total_limit = self.cap.saturating_mul(count);
                for slot in group.iter() {
                    if !permit() {
                        return Ok(());
                    }
                    let Some(root) = trusted_slot(primary, slot)? else {
                        if let Some(targets) = pressure_targets.as_deref_mut() {
                            targets.recover_target(slot, summary);
                        }
                        continue;
                    };
                    if let Some(targets) = pressure_targets.as_deref_mut() {
                        targets.add(root.clone());
                    }
                    let cap = PoolCap(self.cap, total_limit, group.clone());
                    // A build in a target nested in this root does not use the root's own
                    // profiles.
                    let nested = Some(nested_dirs(&root).into());
                    if !capped_artifacts(&root, &root, cap, nested, now, found, permit)? {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    /// Cargo targets nested in a shared root (`<shared>/<name>`, an agent's own
    /// CARGO_TARGET_DIR): each is capped like a pool slot, and removed whole when idle. The
    /// indices of the whole-target candidates go to `sweep`.
    fn nested_targets<'a>(
        &'a self,
        other_targets: impl Iterator<Item = &'a PathBuf>,
        found: &mut Vec<Candidate>,
        sweep: &mut Vec<usize>,
        now: SystemTime,
        permit: &mut impl FnMut() -> bool,
    ) -> io::Result<()> {
        let roots = self.shared.iter().chain(other_targets).flat_map(|root| {
            let primary = root.canonicalize().ok();
            let pool = crate::cargo_pool::pool_root(primary.as_deref().unwrap_or(root))
                .ok()
                .filter(|pool| pool.symlink_metadata().is_ok_and(|meta| meta.is_dir()))
                .and_then(|pool| pool.canonicalize().ok());
            primary
                .into_iter()
                .map(|path| (path, false))
                .chain(pool.map(|pool| (pool, true)))
        });
        for (primary, is_pool) in roots {
            for path in nested_dirs(&primary) {
                if !permit() {
                    return Ok(());
                }
                let run_target = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(crate::run::record::valid_run_id);
                if is_pool && !run_target {
                    continue;
                }
                let mut whole = Candidate::new(path.clone(), primary.clone(), now - IDLE_SCRATCH)?;
                whole.maintenance = true;
                whole.run_target = run_target;
                sweep.push(found.len());
                found.push(whole);
                if run_target {
                    // Run targets are reclaimed whole, leaving builds and warm slots alone.
                    continue;
                }
                let group: std::sync::Arc<[PathBuf]> = vec![path.clone()].into();
                let cap = crate::shared_target::PoolCap(self.cap, self.cap, group);
                if !capped_artifacts(&path, &primary, cap, None, now, found, permit)? {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

/// Profile and output directories of a Cargo target root, never a nested target.
const PROFILES: [&str; 5] = ["debug", "release", "tmp", "doc", "package"];
const LEGACY_REVIEW_TARGET: &str = "plangraph-review-shared-cargo-target";

/// Cargo targets nested in a target root: real directories with their own target markers.
fn nested_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return vec![];
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| !PROFILES.iter().any(|name| entry.file_name() == *name))
        .map(|entry| entry.path())
        .filter(|path| crate::private_targets::cargo_target(path))
        .collect()
}
/// Scratch younger than this stays, also under disk pressure.
const IDLE_SCRATCH: Duration = Duration::from_secs(1800);
/// Scratch and nested targets idle this long go also without disk pressure.
pub const SWEEP_AFTER: Duration = Duration::from_secs(6 * 3600);

/// The profile and build-unit candidates of one capped target root (a pool slot or a nested
/// target). False when the discovery budget ran out.
fn capped_artifacts(
    root: &Path,
    boundary: &Path,
    cap: crate::shared_target::PoolCap,
    nested: Option<std::sync::Arc<[PathBuf]>>,
    now: SystemTime,
    found: &mut Vec<Candidate>,
    permit: &mut impl FnMut() -> bool,
) -> io::Result<bool> {
    use crate::shared_target::{debug_artifacts, STALE_AFTER};
    let mut paths = debug_artifacts(root)?;
    for name in ["debug", "release"] {
        let path = root.join(name);
        if path.is_dir() && !paths.contains(&path) {
            paths.push(path);
        }
    }
    for path in paths {
        if !permit() {
            return Ok(false);
        }
        let mut item = Candidate::new(path, boundary.to_path_buf(), now - STALE_AFTER)?;
        item.scope = root.to_path_buf();
        item.lease_root = root.to_path_buf();
        item.maintenance = true;
        item.cap = Some(cap.clone());
        if let Some(nested) = &nested {
            item.nested = nested.clone();
        }
        found.push(item);
    }
    Ok(true)
}

/// Above the cleanup floor, select the idle cutoff for the kind of scratch.
/// Under pressure the candidate keeps its shorter rebuildable-scratch cutoff.
fn sweep_idle(
    found: &mut [Candidate],
    sweep: &[usize],
    devices: &std::collections::BTreeMap<u64, Device>,
    now: SystemTime,
) {
    for &index in sweep {
        let Some(item) = found.get_mut(index) else {
            continue;
        };
        let device = devices.get(&item.identity.0);
        let calm = device.and_then(|row| Some(row.start_free_bytes? >= row.cleanup_floor_bytes));
        if calm == Some(true) {
            item.cutoff = now - affected_scratch::sweep_after(item.selector_scratch, SWEEP_AFTER);
            item.maintenance = true;
        } else {
            item.maintenance = false;
        }
    }
}

/// A candidate's freshness and ownership walk, held under its removal lease.
pub struct FinalProof {
    pub(super) item: Candidate,
    uid: u32,
    lease: Option<ExclusiveLease>,
    walk: ArtifactWalk,
    check_age: bool,
}

impl FinalProof {
    /// Acquire the nonblocking owner lease before inspecting any candidate contents.
    pub fn begin(item: Candidate) -> Result<Self, &'static str> {
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        item.safe(uid)?;
        let lease = item.lease()?;
        let mut item = item;
        item.lease_held = lease.is_some();
        Ok(Self {
            item,
            uid,
            lease,
            walk: ArtifactWalk::default(),
            check_age: true,
        })
    }

    /// Hold the existing target lease and validate all ordinary safety rules except age.
    pub(crate) fn begin_pressure(item: Candidate) -> Result<Self, &'static str> {
        let mut proof = Self::begin(item)?;
        proof.check_age = false;
        Ok(proof)
    }

    /// Return the allocated size and the bytes credited if all measured names are removed.
    pub(crate) fn measured_output(&self) -> (u64, u64) {
        (self.walk.bytes, self.walk.credit)
    }

    /// The measured paths below the held target, including build lock files.
    pub(crate) fn measured_paths(&self) -> impl Iterator<Item = &Path> {
        self.walk.paths()
    }

    /// Check for replacements since the locked ownership walk.
    pub(crate) fn unchanged(&self, end: Instant) -> bool {
        self.walk.unchanged(|| Instant::now() < end) == Some(true)
    }

    /// Prove that the renamed directory still contains the output that was measured.
    pub(crate) fn unchanged_after_rename(&self, parked: &Path, end: Instant) -> bool {
        self.walk
            .unchanged_after_rename(&self.item.path, parked, || Instant::now() < end)
    }

    /// Continue until EOF or the current deadline, restarting stale observations under the lease.
    pub fn advance(&mut self, room: impl Fn() -> bool) -> Result<bool, &'static str> {
        self.item.safe(self.uid)?;
        match self.walk.unchanged(&room) {
            Some(false) => self.walk = ArtifactWalk::default(),
            Some(true) => (),
            None => return Ok(false),
        }
        while room() && !self.walk.complete {
            self.walk.step(
                &self.item.path,
                self.check_age.then_some(self.item.cutoff),
                self.item.identity.0,
                self.uid,
                self.item.fixtures,
                self.item.hand_writer,
            )?;
        }
        Ok(self.walk.complete)
    }

    /// Recheck that the measured candidate still identifies the same safe removal unit.
    fn confirm_identity(&self) -> io::Result<()> {
        if !self.walk.complete {
            return Err(io::Error::other("candidate proof incomplete"));
        }
        self.item.safe(self.uid).map_err(io::Error::other)
    }

    /// Park hand-writer output and refresh process evidence against its held directory.
    pub(super) fn remove_hand_writer(
        &self,
        apply: bool,
        state: Option<&Path>,
        end: Option<Instant>,
        allowed: impl FnOnce() -> io::Result<bool>,
        before_unlink: impl FnOnce() -> bool,
        check_parked: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<Option<u64>> {
        self.confirm_identity()?;
        if !allowed()?
            || fs::symlink_metadata(&self.item.path)
                .ok()
                .map(|meta| stamp(&meta))
                != self.walk.root_stamp()
            || self
                .walk
                .unchanged(|| end.is_none_or(|end| Instant::now() < end))
                != Some(true)
        {
            return Ok(None);
        }
        let original = self
            .item
            .hand_writer_original
            .as_deref()
            .unwrap_or(&self.item.path);
        let repo = Some(self.item.scope.as_path());
        if apply {
            crate::cleanup_policy::remove_until(
                original,
                repo,
                state,
                "disk-hygiene",
                end,
                || {
                    crate::cleanup_policy::last_step(end, before_unlink, || {
                        crate::disk_runtime::with_cleanup_fds(
                            self.lease.iter().map(ExclusiveLease::file),
                            || {
                                crate::hand_writer_output::reclaim(
                                    &self.item.scope,
                                    original,
                                    self.item.identity,
                                    self.item.hand_writer_original.is_some(),
                                    end,
                                    || Ok(()),
                                    check_parked,
                                )
                            },
                        )
                    })
                },
            )?;
        } else {
            let policy = crate::cleanup_policy::Policy::load()?;
            if self.item.hand_writer_original.is_some() {
                check_parked(&self.item.path)?;
                policy.check_relocated(original, &self.item.path, Some(&self.item.scope), end)?;
            } else {
                policy.check_until(original, repo, end)?;
            }
        }
        Ok(Some(self.walk.credit))
    }

    /// Apply a completed proof after refreshing protection. Return bytes only for an allowed action.
    pub fn remove(
        &self,
        apply: bool,
        state: Option<&Path>,
        end: Option<Instant>,
        allowed: impl FnOnce() -> io::Result<bool>,
        before_unlink: impl FnOnce() -> bool,
    ) -> io::Result<Option<u64>> {
        if self.item.hand_writer {
            return Err(io::Error::other(
                "hand-writer output requires a post-rename process check",
            ));
        }
        self.confirm_identity()?;
        let mut authorized = Ok(false);
        let repo = crate::cleanup_policy::enclosing_repo(&self.item.path)?;
        let recorded;
        let repo = if self.item.run_target {
            let state =
                state.ok_or_else(|| io::Error::other("private target run state unavailable"))?;
            let id = self
                .item
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| io::Error::other("invalid run target name"))?;
            let policy = crate::cleanup_policy::Policy::load()?;
            recorded = crate::sweep_runs::target_run_ownership(state, id, end, &policy)?;
            if recorded.active || recorded.protected {
                return Ok(None);
            }
            recorded.repo.as_deref().or(repo)
        } else {
            repo
        };
        let removed = remove_guarded_until(
            &self.item.boundary,
            &self.item.path,
            apply,
            (repo, state, "disk-hygiene"),
            end,
            |path| {
                authorized = allowed();
                matches!(authorized, Ok(true))
                    && fs::symlink_metadata(path).ok().map(|meta| stamp(&meta))
                        == self.walk.root_stamp()
            },
            before_unlink,
        )?;
        authorized?;
        Ok(removed.then_some(self.walk.credit))
    }
}

#[cfg(test)]
#[path = "disk_hygiene_discovery_tests.rs"]
mod tests;
