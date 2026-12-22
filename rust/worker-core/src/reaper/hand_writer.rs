//! Safety proofs for removing hand-launched writer clones and their Cargo caches.
use super::{
    checkout_target_paths, has_checkout_target, keep, reject_protected, root_io, target_lease,
    unavailable, with_cleanup, Cleanup, CleanupBusy, Mode, PullReader, CARGO_TARGETS,
};
use crate::{
    cleanup_policy::Policy,
    disk_hygiene::Report,
    main_target::{
        advertised_origin_tips, checked_branch, checkout_head, fetch_origin, git_status,
        ignored_target, index_exposes_changes, standalone_checkout,
    },
    merged_sweep, private_targets, reap_journal, sweep_facts,
};
use std::{
    cell::Cell,
    env, fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Read the same site root list for maintenance and disk-pressure passes.
pub fn hand_writer_roots() -> Vec<PathBuf> {
    crate::work_disks::configured_list(env::var_os("PLANGRAPH_HAND_WRITER_ROOTS").as_deref())
        .unwrap_or_default()
}

/// Admit a real configured parent without following a relocated or redirected root.
pub fn validate_hand_writer_root(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || path.parent().is_none() || path.canonicalize()? != path {
        return Err(io::Error::other("invalid hand-writer root"));
    }
    reap_journal::directory(path).map(drop)
}

/// Require explicit per-host opt-in for both hand-writer cleanup modes.
pub fn hand_writer_apply() -> bool {
    env::var_os("PLANGRAPH_HAND_WRITER_APPLY").is_some_and(|value| value == "1")
}

/// Inspect configured roots and report or apply the authorized removals.
pub fn reap_hand_writers(mode: Mode) -> io::Result<Report> {
    let roots = hand_writer_roots();
    let dry_run = !hand_writer_apply();
    if roots.is_empty() {
        return Ok(Report {
            dry_run,
            ..Report::default()
        });
    }
    match with_cleanup(Duration::from_secs(600), |cleanup, report| {
        report.dry_run = dry_run;
        cleanup.hand_writers(&roots, mode, &sweep_facts::origin_branch_pulls, report);
    }) {
        Err(error)
            if error
                .get_ref()
                .is_some_and(|cause| cause.is::<CleanupBusy>()) =>
        {
            Ok(Report {
                dry_run,
                skipped: vec![error.to_string()],
                ..Report::default()
            })
        }
        result => result,
    }
}

impl Cleanup<'_> {
    /// Run the hand-writer policy for a scheduled or pressure-triggered pass.
    pub(crate) fn hand_writers(
        &self,
        roots: &[PathBuf],
        mode: Mode,
        pulls: &PullReader<'_>,
        report: &mut Report,
    ) {
        let config = crate::cargo_pool::cap_config_file()
            .map(|path| path.with_file_name("protected-projects.json"));
        Pass {
            cleanup: self,
            pulls,
            config: config.as_deref(),
            apply: hand_writer_apply(),
        }
        .inspect(roots, mode, report);
    }
}

pub(super) struct Pass<'a> {
    pub(super) cleanup: &'a Cleanup<'a>,
    pub(super) pulls: &'a PullReader<'a>,
    pub(super) config: Option<&'a Path>,
    pub(super) apply: bool,
}

impl Pass<'_> {
    /// Keep detached checkouts and surface branch probe errors while time remains.
    fn branch(&self, clone: &Path) -> io::Result<String> {
        checked_branch(clone, self.cleanup.end)
            .or_else(|error| {
                self.cleanup.check_time()?;
                Err(unavailable("checkout branch unavailable", error))
            })?
            .ok_or_else(|| io::Error::other("no checked-out branch"))
    }

    /// Discover direct children, retaining each root and candidate failure.
    pub(super) fn inspect(&self, roots: &[PathBuf], mode: Mode, report: &mut Report) {
        for root in roots {
            if let Err(error) = self.inspect_root(root, mode, report) {
                keep(report, root, error);
            }
        }
    }

    /// Enumerate names without entering any checkout before its pull lookup.
    fn inspect_root(&self, root: &Path, mode: Mode, report: &mut Report) -> io::Result<()> {
        self.cleanup.validate_root(root)?;
        validate_hand_writer_root(root).map_err(root_io)?;
        for entry in fs::read_dir(root).map_err(root_io)? {
            self.cleanup.check_time()?;
            let clone = entry.map_err(root_io)?.path();
            if let Err(error) = self.reap_clone(root, &clone, mode, report) {
                keep(report, &clone, error);
            }
        }
        Ok(())
    }

    /// Bind terminal PR evidence to this standalone checkout's branch, HEAD and origin.
    fn reap_clone(
        &self,
        root: &Path,
        clone: &Path,
        mode: Mode,
        report: &mut Report,
    ) -> io::Result<()> {
        self.cleanup.directory_metadata(root, clone)?;
        if mode == Mode::TargetsOnly && !has_checkout_target(clone) {
            return Ok(());
        }
        if !clone.join(".git").symlink_metadata()?.is_dir() {
            return Err(io::Error::other("not a standalone clone"));
        }
        let end = self.cleanup.end;
        let branch = self.branch(clone)?;
        if matches!(branch.as_str(), "main" | "master") {
            return Err(io::Error::other("default branch"));
        }
        let proof = CloneProof {
            pass: self,
            root,
            clone,
            head: head(clone, &branch, end)?,
            branch,
            origin: origin(clone, end)?,
            initial_publication: Cell::new(false),
        };
        proof.finished()?;
        for (relative, target) in checkout_target_paths(clone) {
            if let Err(error) = proof.reap(&target, Some(relative), report) {
                keep(report, &target, error);
            }
        }
        if mode == Mode::ClonesAndTargets {
            proof.reap(clone, None, report)?;
        }
        Ok(())
    }
}

struct CloneProof<'a> {
    pass: &'a Pass<'a>,
    root: &'a Path,
    clone: &'a Path,
    branch: String,
    head: Vec<u8>,
    origin: Vec<u8>,
    initial_publication: Cell<bool>,
}

impl CloneProof<'_> {
    /// Require a completed pull, with open pulls taking precedence.
    fn finished(&self) -> io::Result<()> {
        self.pass.cleanup.check_time()?;
        let rows = (self.pass.pulls)(self.clone, &self.branch, &self.origin).map_err(|error| {
            if error
                .get_ref()
                .is_some_and(|cause| cause.is::<sweep_facts::NoHostedOrigin>())
            {
                error
            } else {
                unavailable("PR lookup unavailable", error)
            }
        })?;
        if rows.iter().any(|row| row.state == "OPEN") {
            return Err(io::Error::other("open PR"));
        }
        if rows
            .iter()
            .any(|row| matches!(row.state.as_str(), "MERGED" | "CLOSED"))
        {
            return Ok(());
        }
        Err(io::Error::other("no merged or closed PR"))
    }

    /// Apply the required site list and built-in project names.
    fn policy(&self, path: &Path) -> io::Result<Policy> {
        reject_protected(path)?;
        let policy = self
            .pass
            .config
            .ok_or_else(|| io::Error::other("site config directory unavailable"))
            .and_then(Policy::load_required)
            .map_err(|error| unavailable("project protection unavailable", error))?;
        policy.check(path, Some(self.clone))?;
        Ok(policy)
    }

    /// Require a real, tagged target which Git considers entirely ignored output.
    fn cache(&self, relative: &str) -> io::Result<()> {
        let path = self.clone.join(relative);
        reap_journal::directory(&path)?;
        if !private_targets::has_cache_tag(&path) {
            return Err(io::Error::other("missing or invalid Cargo cache tag"));
        }
        if !ignored_target(self.clone, relative, self.pass.cleanup.end)
            .map_err(|error| unavailable("checkout status unavailable", error))?
        {
            return Err(io::Error::other(
                "target contains tracked or non-ignored files",
            ));
        }
        Ok(())
    }

    /// Confirm Git's own checkout identity and refuse local work outside verified Cargo caches.
    fn clean(&self, target: Option<&str>) -> io::Result<()> {
        let end = self.pass.cleanup.end;
        if !standalone_checkout(self.clone, end)
            .map_err(|error| unavailable("checkout identity unavailable", error))?
            || (target.is_none()
                && merged_sweep::inventory(self.clone)
                    .map_err(|error| unavailable("checkout inventory unavailable", error))?
                    .len()
                    != 1)
        {
            return Err(io::Error::other("clone owns or uses another checkout"));
        }
        let status = sweep_facts::checkout_status(self.clone, end)
            .map_err(|error| unavailable("checkout status unavailable", error))?;
        if !index_exposes_changes(self.clone, end)
            .map_err(|error| unavailable("checkout status unavailable", error))?
        {
            return Err(io::Error::other(
                "dirty checkout: index hides local changes",
            ));
        }
        if let Some(relative) = target {
            self.cache(relative)?;
        }
        let mut proven = target.into_iter().collect::<Vec<_>>();
        for row in status
            .split(|&byte| byte == 0)
            .filter(|row| !row.is_empty())
        {
            let relative = row
                .strip_prefix(b"!! ")
                .and_then(|ignored| {
                    CARGO_TARGETS.iter().copied().find(|relative| {
                        ignored
                            .strip_prefix(relative.as_bytes())
                            .is_some_and(|suffix| suffix.starts_with(b"/"))
                    })
                })
                .ok_or_else(|| io::Error::other("dirty checkout"))?;
            if !proven.contains(&relative) {
                self.cache(relative)?;
                proven.push(relative);
            }
        }
        Ok(())
    }

    /// Require the same branch, HEAD and fetch origin used for the pull and publication checks.
    fn unchanged(&self) -> io::Result<()> {
        let end = self.pass.cleanup.end;
        if self.pass.branch(self.clone)? != self.branch
            || head(self.clone, &self.branch, end)? != self.head
        {
            return Err(io::Error::other("branch or HEAD changed"));
        }
        if origin(self.clone, end)? != self.origin {
            return Err(io::Error::other("origin changed"));
        }
        Ok(())
    }

    /// Refuse to delete a clone over a cache kept by a separate guard.
    fn caches_cleared(&self, target: Option<&str>, projected: &[&str]) -> io::Result<()> {
        if target.is_none()
            && checkout_target_paths(self.clone).any(|(relative, _)| !projected.contains(&relative))
        {
            return Err(io::Error::other("Cargo cache retained"));
        }
        Ok(())
    }

    /// Run the ordered gates before measuring, then refresh authority beside unlink.
    fn reap(&self, path: &Path, target: Option<&str>, report: &mut Report) -> io::Result<()> {
        let cleanup = self.pass.cleanup;
        let meta = cleanup.directory_metadata(self.root, path)?;
        let git = self.clone.join(".git");
        let own_git = target.is_none().then_some(git.as_path());
        let policy = self.policy(path)?;
        cleanup.walk(path, own_git, &policy, false)?;
        self.clean(target)?;
        self.unchanged()?;
        if !self.initial_publication.get() {
            published(self.clone, cleanup.end)?;
            self.initial_publication.set(true);
        }
        let projected: Vec<_> = CARGO_TARGETS
            .iter()
            .copied()
            .filter(|relative| report.projected.covers(&self.clone.join(relative)))
            .collect();
        self.caches_cleared(target, &projected)?;
        cleanup.check_use(path)?;
        let _lease = target.map(|_| target_lease(path, false)).transpose()?;
        let bytes = cleanup.walk(path, own_git, &policy, true)?;
        let rule = if target.is_some() {
            "finished-cargo-target"
        } else {
            "finished-hand-writer-clone"
        };
        cleanup.remove(
            self.root,
            path,
            self.clone,
            &meta,
            bytes,
            (self.pass.apply, rule),
            || {
                self.finished()?;
                cleanup.walk(path, own_git, &self.policy(path)?, false)?;
                self.clean(target)?;
                self.caches_cleared(target, &projected)?;
                published(self.clone, cleanup.end)?;
                self.unchanged()
            },
            report,
        )?;
        Ok(())
    }
}

/// Require a valid full object ID for the checked-out commit.
fn head(clone: &Path, branch: &str, end: Instant) -> io::Result<Vec<u8>> {
    checkout_head(clone, branch, end)
        .map_err(|error| unavailable("checkout HEAD unavailable", error))?
        .ok_or_else(|| io::Error::other("unborn HEAD"))
}

/// Pin the fetch origin to which the pull and publication evidence applies.
fn origin(clone: &Path, end: Instant) -> io::Result<Vec<u8>> {
    fetch_origin(clone, end)
        .map_err(|error| unavailable("PR origin unavailable", error))?
        .ok_or_else(|| io::Error::other("no origin remote"))
}

/// Exclude only currently advertised commits, so stale tracking refs cannot release a clone.
fn published(clone: &Path, end: Instant) -> io::Result<()> {
    let tips = advertised_origin_tips(clone, end)
        .map_err(|error| unavailable("remote publication unavailable", error))?;
    let Some(tips) = tips else {
        return Err(io::Error::other("no advertised origin refs"));
    };
    let args = [
        "--no-replace-objects",
        "rev-list",
        "--ignore-missing",
        "--max-count=1",
        "--all",
        "--reflog",
        "--stdin",
    ];
    let proof = git_status(clone, &args, end, Some(tips))
        .map_err(|error| unavailable("publication proof unavailable", error))?;
    if !proof.status.success() {
        return Err(unavailable(
            "publication proof unavailable",
            io::Error::other(format!("git rev-list: {}", proof.status)),
        ));
    }
    if !proof.stdout.is_empty() {
        return Err(io::Error::other("unpushed commits"));
    }
    Ok(())
}
