//! Discovery one root at a time. A pass that runs out of its window resumes with the next
//! root; candidates keep the same order whichever root the pass started with.
use super::{super::cursor, *};
#[path = "disk_hygiene_plan_scan_roots.rs"]
mod roots;
use crate::disk_hygiene::{display_path, HygieneInventory};
use std::{cell::Cell, collections::BTreeSet};

/// One configured root of a discovery pass.
enum Root {
    Writers(PathBuf),
    Worktrees,
    /// A scratch root, a cache or a legacy target container.
    Targets {
        root: PathBuf,
        only_fast_checks: bool,
    },
    BuildParent(PathBuf),
    SharedPools,
    NestedTargets,
    Shm(PathBuf),
}

/// What one root contributed; `sweep` indexes into `items`.
#[derive(Default)]
struct Found {
    items: Vec<Candidate>,
    sweep: Vec<usize>,
}

/// Facts all roots of one pass share.
struct Facts<'a> {
    policy: crate::cleanup_policy::Policy,
    protected_repo: bool,
    now: SystemTime,
    end: Instant,
    clock: &'a dyn Fn() -> Instant,
    excluded: Vec<PathBuf>,
    cache: PathBuf,
    legacy_roots: Vec<PathBuf>,
    mounted: Vec<PathBuf>,
    historical: Option<PathBuf>,
    legacy_primary: Option<&'a Path>,
    initial: Option<&'a HygieneInventory>,
    /// Set when a root could not be finished inside the window.
    cut: Cell<bool>,
    owned_worktree_devices: std::cell::RefCell<BTreeSet<u64>>,
}

impl Root {
    fn path<'a>(&'a self, layout: &'a Layout<'_>) -> Option<&'a Path> {
        match self {
            Self::Writers(path) | Self::BuildParent(path) | Self::Shm(path) => Some(path),
            Self::Targets { root, .. } => Some(root),
            Self::Worktrees => Some(layout.repo),
            Self::SharedPools | Self::NestedTargets => layout.shared.first().map(PathBuf::as_path),
        }
    }

    /// The name the cursor binds to and the report lists.
    fn label(&self, layout: &Layout<'_>) -> String {
        let kind = match self {
            Self::Writers(_) => "writer-root",
            Self::Worktrees => "worktrees",
            Self::Targets {
                only_fast_checks: false,
                ..
            } => "targets",
            Self::Targets { .. } => "fast-check-cache",
            Self::BuildParent(_) => "build-parent",
            Self::SharedPools => "shared-pools",
            Self::NestedTargets => "nested-targets",
            Self::Shm(_) => "shm",
        };
        match self.path(layout) {
            Some(path) => format!("{kind}:{}", display_path(path)),
            None => kind.to_owned(),
        }
    }
}

impl Layout<'_> {
    #[allow(clippy::too_many_arguments)]
    /// Find eligible units, sampling each device including empty configured cleanup roots.
    pub fn discover_with_build_mounts(
        &self,
        report: &mut HygieneReport,
        budget: &Budget<'_>,
        thresholds: crate::disk_hygiene::Thresholds,
        sample: impl Fn(&Path) -> io::Result<crate::disk_runtime::DiskSpace>,
        initial: Option<&HygieneInventory>,
        build_inventory: (
            &[crate::cargo_build_target::BuildRoot],
            &[crate::cargo_build_target::Sample],
        ),
        legacy_primary: Option<&Path>,
        state: Option<&Path>,
        hand_writer_roots: &[PathBuf],
    ) -> io::Result<Vec<Candidate>> {
        let clock = budget.clock;
        let tick = clock();
        let end = tick + budget.discover_for;
        let now = SystemTime::now();
        let policy = crate::cleanup_policy::Policy::load()?;
        let (builds, skipped) = build_inventory;
        let unavailable_mounts: Vec<_> = crate::work_disks::configured_mounts()
            .into_iter()
            .chain(skipped.iter().map(|row| row.mount.clone()))
            .filter(|mount| hand_writer_roots.iter().any(|root| root.starts_with(mount)))
            .filter(|mount| crate::disk_pressure::validate_work_mount(mount).is_err())
            .collect();
        let writer_roots =
            site_roots::hand_writer_roots(hand_writer_roots, &unavailable_mounts, report);
        let protected_repo = policy.protects_repo(self.repo)?;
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
            .chain(builds.iter().map(|row| row.primary.clone()))
            .chain(historical.iter().cloned())
            .collect();
        let mut excluded = crate::cargo_pool::hygiene_exclusions(&all_shared, self.home);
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
        let facts = Facts {
            policy,
            protected_repo,
            now,
            end,
            clock,
            excluded,
            cache: Self::cache_parent(self.home, self.cache),
            legacy_roots: idle_targets::LEGACY_CONTAINERS
                .iter()
                .filter_map(|path| self.home.join(path).canonicalize().ok())
                .collect(),
            mounted: builds
                .iter()
                .filter(|row| row.writable)
                .map(|row| row.primary.clone())
                .collect(),
            historical,
            legacy_primary,
            initial,
            cut: Cell::new(false),
            owned_worktree_devices: Default::default(),
        };
        let roots = self.scan_roots(&writer_roots, &facts);
        let (found, unseen) = self.scan_from_cursor(&roots, &facts, budget, report, state)?;
        let (mut items, sweep) = self.merge_found(&roots, found, &unseen);
        for row in builds.iter().filter(|row| !row.writable) {
            report.keep_boundary(row.mount.clone(), "read_only");
        }
        self.sample_cleanup_devices(
            &items,
            facts.owned_worktree_devices.into_inner(),
            builds,
            &writer_roots,
            state,
            report,
            thresholds,
            sample,
        );
        sweep_idle(&mut items, &sweep, &report.devices, now);
        report
            .stage_durations
            .insert("discovery", clock().duration_since(tick).as_secs_f64());
        Ok(items)
    }

    /// The configured roots in the order their candidates take precedence.
    fn scan_roots(&self, writer_roots: &[PathBuf], facts: &Facts<'_>) -> Vec<Root> {
        let mut roots: Vec<_> = writer_roots.iter().cloned().map(Root::Writers).collect();
        roots.push(Root::Worktrees);
        let targets = |root: &PathBuf, only_fast_checks| Root::Targets {
            root: root.clone(),
            only_fast_checks,
        };
        roots.extend(
            self.scratch
                .iter()
                .chain([&facts.cache])
                .chain(&facts.legacy_roots)
                .map(|root| targets(root, false)),
        );
        roots.push(targets(&self.home.join(".cache"), true));
        let parent = self
            .shared
            .iter()
            .find(|root| Some(root.as_path()) == facts.legacy_primary)
            .and_then(|root| root.parent());
        let mounted_parents = facts.mounted.iter().filter_map(|root| root.parent());
        let mut visited = std::collections::HashSet::new();
        roots.extend(
            parent
                .into_iter()
                .chain(mounted_parents)
                .filter_map(|root| root.canonicalize().ok())
                .filter(|path| visited.insert(path.clone()))
                .map(Root::BuildParent),
        );
        roots.extend([Root::SharedPools, Root::NestedTargets]);
        roots.extend(self.shm.map(|root| Root::Shm(root.to_path_buf())));
        roots
    }

    /// Join the candidates in precedence order. Writer roots and worktrees check Git state, so
    /// while one was not seen, another root's candidate inside its area waits for it.
    fn merge_found(
        &self,
        roots: &[Root],
        found: Vec<Found>,
        unseen: &[usize],
    ) -> (Vec<Candidate>, Vec<usize>) {
        let mut areas = vec![];
        for &owner in unseen {
            match &roots[owner] {
                Root::Writers(path) => areas.push((owner, path.as_path())),
                Root::Worktrees => areas.extend(
                    std::iter::once(self.repo)
                        .chain(self.roots.iter().map(PathBuf::as_path))
                        .map(|path| (owner, path)),
                ),
                _ => (),
            }
        }
        let mut items = vec![];
        let mut sweep = vec![];
        for (index, root) in found.into_iter().enumerate() {
            let swept: BTreeSet<_> = root.sweep.into_iter().collect();
            for (position, item) in root.items.into_iter().enumerate() {
                let waits = !item.hand_writer
                    && areas
                        .iter()
                        .any(|(owner, area)| *owner != index && item.path.starts_with(area));
                if waits {
                    continue;
                }
                if swept.contains(&position) {
                    sweep.push(items.len());
                }
                items.push(item);
            }
        }
        (items, sweep)
    }

    /// Scan the roots starting at the stored one, until the window or the entry budget ends.
    /// A root cut after others goes first next time; one cut with the whole window to itself
    /// is passed over, so every root gets its turn.
    fn scan_from_cursor(
        &self,
        roots: &[Root],
        facts: &Facts<'_>,
        budget: &Budget<'_>,
        report: &mut HygieneReport,
        state: Option<&Path>,
    ) -> io::Result<(Vec<Found>, Vec<usize>)> {
        let labels: Vec<_> = roots.iter().map(|root| root.label(self)).collect();
        let before = cursor::Cursor::load(state, &mut report.summary.skipped);
        let first = before.first_root(&labels);
        let mut found: Vec<_> = roots.iter().map(|_| Found::default()).collect();
        let left = Cell::new(budget.discovery_entries);
        let room = || left.get() != 0 && (facts.clock)() < facts.end;
        let mut permit = || {
            let room = room();
            left.set(left.get().saturating_sub(1));
            facts.cut.set(facts.cut.get() || !room);
            room
        };
        let mut next = 0;
        let mut unseen = vec![];
        for position in 0..roots.len() {
            let index = (first + position) % roots.len();
            if room() {
                self.scan_root(&roots[index], facts, report, &mut found[index], &mut permit)?;
                if !facts.cut.get() {
                    continue;
                }
            }
            next = if position == 0 {
                (index + 1) % roots.len()
            } else {
                index
            };
            unseen.extend((position..roots.len()).map(|step| (first + step) % roots.len()));
            for &index in &unseen {
                report.roots_left.push(labels[index].clone());
                let Some(path) = roots[index].path(self) else {
                    continue;
                };
                let named = report
                    .kept
                    .iter()
                    .any(|row| row.path == path && row.reason == "discovery_budget");
                if !named {
                    report.keep_boundary(path.to_path_buf(), "discovery_budget");
                }
            }
            break;
        }
        let mut after = before.clone();
        after.resume_at(next, &labels);
        after.store(&before, state, &mut report.summary.skipped);
        Ok((found, unseen))
    }
}
