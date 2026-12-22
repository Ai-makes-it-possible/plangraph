//! Candidate discovery and bounded ranking measurements for disk hygiene.
use super::*;
use crate::{
    affected_scratch,
    cargo_cache::ExclusiveLease,
    cargo_pool_trim::{remove_guarded_if, stamp},
    disk_hygiene::Device,
    idle_targets,
};
use std::{os::unix::fs::MetadataExt, time::SystemTime};
#[path = "disk_hygiene_devices.rs"]
mod devices;
#[path = "disk_hygiene_plan_scan.rs"]
mod scan;
#[path = "disk_hygiene_shm.rs"]
mod shm;
#[path = "disk_hygiene_plan_site_roots.rs"]
mod site_roots;
use shm::pytest_run;
pub(super) fn rank_candidate(
    row: &mut Ranked,
    item: &Candidate,
    budget: &Budget<'_>,
    uid: u32,
    deadline: Instant,
    left: &mut usize,
    resuming: bool,
) {
    let tick = (budget.clock)();
    let end = deadline.min(tick + budget.candidate_for.saturating_sub(row.spent));
    let result = (|| {
        item.safe(uid)?;
        let _lease = item.lease()?;
        if let Some(observed) = row.walk.root_stamp() {
            let current = fs::symlink_metadata(&item.path).map_err(|_| "probe_unavailable")?;
            if stamp(&current) != observed {
                row.walk = ArtifactWalk::default();
            }
        }
        if resuming {
            match row.walk.unchanged(|| (budget.clock)() < end) {
                Some(false) => row.walk = ArtifactWalk::default(),
                Some(true) if row.walk.root_stamp().is_none() => row.walk = ArtifactWalk::default(),
                Some(true) => (),
                None => {
                    row.spent = budget.candidate_for;
                    return Ok(());
                }
            }
        }
        let count = budget
            .slice_entries
            .min(budget.candidate_entries - row.work)
            .min(*left);
        for _ in 0..count {
            if row.walk.complete || (budget.clock)() >= end {
                break;
            }
            row.measured = true;
            row.work += 1;
            *left -= 1;
            row.walk
                .step(&item.path, item.cutoff, item.identity.0, uid, item.fixtures)?;
        }
        Ok(())
    })();
    row.reason = result.err();
    row.spent += (budget.clock)().saturating_duration_since(tick);
}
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
        thresholds: crate::disk_hygiene::Thresholds,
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
        )
    }

    /// Prove the candidate is still an eligible cache or scratch unit before removal.
    pub fn protection(
        &self,
        item: &Candidate,
        state: &Path,
        end: Instant,
    ) -> io::Result<Option<&'static str>> {
        let policy = crate::cleanup_policy::Policy::load().map_err(super::source_failed)?;
        if policy.protects_path(&item.path) {
            return Ok(Some("protected_project"));
        }
        if item.run_target {
            let id = item
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| io::Error::other("invalid run target name"))?;
            let owner = crate::sweep_runs::target_run_ownership(state, id, Some(end), &policy)?;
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
            if crate::cargo_pool_trim::hygiene_slot_leased(&item.scope, state)? {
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

    fn pool_candidates<'a>(
        &self,
        found: &mut Vec<Candidate>,
        summary: &mut super::super::Report,
        now: SystemTime,
        permit: &mut impl FnMut() -> bool,
        mounted: impl Iterator<Item = &'a PathBuf>,
        legacy_primary: Option<&Path>,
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
            let path = crate::workspace_launch::resolved(path).unwrap_or(path.to_path_buf());
            if let Some((_, stored)) = pools.iter_mut().find(|(known, _)| known == &path) {
                *stored = (*stored).max(role);
            } else {
                pools.push((path, role));
            }
        }
        for (primary, role) in &pools {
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
                        continue;
                    };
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
        let targets = self.shared.iter().chain(other_targets);
        self.nested_below(targets, found, sweep, now, permit)
    }

    /// The nested targets of exactly these roots and their pools.
    fn nested_below<'a>(
        &self,
        targets: impl Iterator<Item = &'a PathBuf>,
        found: &mut Vec<Candidate>,
        sweep: &mut Vec<usize>,
        now: SystemTime,
        permit: &mut impl FnMut() -> bool,
    ) -> io::Result<()> {
        let roots = targets.flat_map(|root| {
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

pub(super) fn rank_slices(
    rows: &mut [(Candidate, Ranked)],
    budget: &Budget<'_>,
    end: Instant,
    refresh: bool,
    held: Option<&Path>,
) {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let mut left = budget.rank_entries;
    loop {
        let before = left;
        for (item, row) in &mut *rows {
            if left == 0 || (budget.clock)() >= end {
                break;
            }
            if row.reason.is_none()
                && !row.walk.complete
                && held != Some(&item.lease_root)
                && row.work < budget.candidate_entries
                && row.spent < budget.candidate_for
            {
                rank_candidate(
                    row,
                    item,
                    budget,
                    uid,
                    end,
                    &mut left,
                    refresh && row.work == 0,
                );
            }
        }
        if left == before {
            break;
        }
    }
    rows.sort_by(|(a, ra), (b, rb)| {
        rb.walk
            .bytes
            .cmp(&ra.walk.bytes)
            .then_with(|| a.path.cmp(&b.path))
    });
}

/// A candidate's freshness and ownership walk, held under its removal lease.
pub struct FinalProof {
    pub(super) item: Candidate,
    uid: u32,
    _lease: Option<ExclusiveLease>,
    walk: ArtifactWalk,
}

impl FinalProof {
    /// Acquire the nonblocking owner lease before inspecting any candidate contents.
    pub fn begin(item: Candidate) -> Result<Self, &'static str> {
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        item.safe(uid)?;
        let lease = item.lease()?;
        Ok(Self {
            item,
            uid,
            _lease: lease,
            walk: ArtifactWalk::default(),
        })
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
                self.item.cutoff,
                self.item.identity.0,
                self.uid,
                self.item.fixtures,
            )?;
        }
        Ok(self.walk.complete)
    }

    /// Apply a completed proof after refreshing protection. Return bytes only for an allowed action.
    pub fn remove(
        &self,
        apply: bool,
        state: Option<&Path>,
        allowed: impl FnOnce() -> io::Result<bool>,
        before_unlink: impl FnOnce() -> bool,
    ) -> io::Result<Option<u64>> {
        if !self.walk.complete {
            return Err(io::Error::other("candidate proof incomplete"));
        }
        self.item.safe(self.uid).map_err(io::Error::other)?;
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
            recorded = crate::sweep_runs::target_run_ownership(state, id, None, &policy)?;
            if recorded.active || recorded.protected {
                return Ok(None);
            }
            recorded.repo.as_deref().or(repo)
        } else {
            repo
        };
        let removed = remove_guarded_if(
            &self.item.boundary,
            &self.item.path,
            apply,
            (repo, state, "disk-hygiene"),
            |path| {
                authorized = allowed();
                matches!(authorized, Ok(true))
                    && fs::symlink_metadata(path).ok().map(|meta| stamp(&meta))
                        == self.walk.root_stamp()
                    && (!apply || before_unlink())
            },
        )?;
        authorized?;
        Ok(removed.then_some(self.walk.credit))
    }
}

#[cfg(test)]
#[path = "disk_hygiene_discovery_tests.rs"]
mod tests;
