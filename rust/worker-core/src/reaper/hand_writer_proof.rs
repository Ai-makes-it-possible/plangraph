//! Git and process evidence bound to a single hand-writer checkout.
use super::super::{checkout_target_paths, reject_protected, CARGO_TARGETS};
use super::git::{checkout_leases, head, ignored_lease, origin, published};
use super::idle::{ignored_modules, newest_change, require_age};
use super::{keep, unavailable, Pass};
use crate::{
    cleanup_policy::Policy,
    disk_hygiene::Report,
    main_target::{git_status, ignored_target, index_exposes_changes, standalone_checkout},
    merged_sweep, private_targets, reap_journal, sweep_facts,
};
use std::{
    cell::Cell,
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, thiserror::Error)]
#[error("status_unreadable: {0}")]
pub(in crate::automatic_reap) struct StatusUnreadable(pub(super) io::Error);

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(super) struct UnfinishedPull(&'static str);

pub(super) struct CloneProof<'a> {
    pass: &'a Pass<'a>,
    root: &'a Path,
    clone: &'a Path,
    branch: String,
    head: Vec<u8>,
    origin: Vec<u8>,
    initial_publication: Cell<bool>,
    default_branch: Cell<bool>,
    newest: Cell<Option<SystemTime>>,
}

impl<'a> CloneProof<'a> {
    /// Bind the probe to the checked-out branch, commit and fetch URL.
    pub(super) fn new(pass: &'a Pass<'a>, root: &'a Path, clone: &'a Path) -> io::Result<Self> {
        let branch = pass.branch(clone)?;
        let end = pass.cleanup.end;
        Ok(Self {
            pass,
            root,
            clone,
            head: head(clone, &branch, end)?,
            origin: origin(clone, end)?,
            branch,
            initial_publication: Cell::new(false),
            default_branch: Cell::new(false),
            newest: Cell::new(None),
        })
    }

    /// A clone whose origin is a local path is left alone: nothing of it can be fetched again.
    pub(super) fn hosted(&self) -> io::Result<()> {
        if !self.pass.allow_local_origins {
            require_hosted(self.clone, &self.origin)?;
        }
        Ok(())
    }

    /// Only a fresh origin HEAD advertisement can bypass the feature-branch pull gate.
    fn origin_default(&self) -> io::Result<bool> {
        self.hosted()?;
        let rows = crate::main_target::git_until(
            self.clone,
            &["ls-remote", "--symref", "origin", "HEAD"],
            self.pass.cleanup.end,
        )
        .map_err(|e| unavailable("remote publication unavailable", e))?;
        let expected = format!("ref: refs/heads/{}\tHEAD", self.branch);
        Ok(rows
            .split(|b| *b == b'\n')
            .any(|row| row == expected.as_bytes()))
    }

    /// Use the cached symbolic HEAD only to choose which authority to consult first.
    fn default_hint(&self) -> bool {
        let expected = format!("refs/remotes/origin/{}\n", self.branch);
        self.default_branch.get()
            || matches!(self.branch.as_str(), "main" | "master")
            || git_status(
                self.clone,
                &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
                self.pass.cleanup.end,
                None,
            )
            .is_ok_and(|output| output.status.success() && output.stdout == expected.as_bytes())
    }
    /// Require a completed pull, with open pulls taking precedence.
    pub(super) fn finished(&self) -> io::Result<()> {
        self.pass.cleanup.check_time()?;
        if self.default_hint() && self.origin_default()? {
            self.default_branch.set(true);
            return Ok(());
        }
        self.default_branch.set(false);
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
            return Err(io::Error::other(UnfinishedPull("open PR")));
        }
        if rows
            .iter()
            .any(|row| matches!(row.state.as_str(), "MERGED" | "CLOSED"))
        {
            return Ok(());
        }
        if self.origin_default().unwrap_or(false) {
            self.default_branch.set(true);
            return Ok(());
        }
        Err(io::Error::other(UnfinishedPull("no merged or closed PR")))
    }

    /// Apply the required site list and built-in project names.
    fn policy(&self, path: &Path) -> io::Result<Policy> {
        reject_protected(path)?;
        let policy = project_policy(self.pass)?;
        policy.check(path, Some(self.clone))?;
        Ok(policy)
    }

    /// Require real build output which Git considers entirely ignored; a Cargo target is tagged.
    fn cache(&self, relative: &str) -> io::Result<()> {
        let path = self.clone.join(relative);
        reap_journal::directory(&path)?;
        if CARGO_TARGETS.contains(&relative) && !private_targets::has_cache_tag(&path) {
            return Err(io::Error::other("missing or invalid Cargo cache tag"));
        }
        if !ignored_target(self.clone, relative, self.pass.cleanup.end)
            .map_err(|error| io::Error::other(StatusUnreadable(error)))?
        {
            return Err(io::Error::other(
                "target contains tracked or non-ignored files",
            ));
        }
        Ok(())
    }

    /// Confirm Git's own checkout identity and refuse local work. With `output_only`, ignored files
    /// beside the removed build output are no work; a removed clone may lose build output alone.
    fn clean(&self, target: Option<&str>, output_only: bool, nested: &[PathBuf]) -> io::Result<()> {
        let end = self.pass.cleanup.end;
        if !standalone_checkout(self.clone, end)
            .map_err(|error| unavailable("checkout identity unavailable", error))?
            || ((target.is_none() || self.default_branch.get())
                && merged_sweep::inventory(self.clone)
                    .map_err(|error| unavailable("checkout inventory unavailable", error))?
                    .len()
                    != 1)
        {
            return Err(io::Error::other("clone owns or uses another checkout"));
        }
        if self.default_branch.get() {
            let stash = git_status(
                self.clone,
                &["rev-parse", "--verify", "--quiet", "refs/stash"],
                end,
                None,
            )
            .map_err(|error| io::Error::other(StatusUnreadable(error)))?;
            match stash.status.code() {
                Some(0) => return Err(io::Error::other("local stash")),
                Some(1) if !self.clone.join(".git/logs/refs/stash").try_exists()? => (),
                Some(1) => return Err(io::Error::other("local stash")),
                _ => {
                    return Err(io::Error::other(StatusUnreadable(io::Error::other(
                        "invalid stash query",
                    ))))
                }
            }
        }
        let status = sweep_facts::checkout_status(self.clone, end)
            .map_err(|error| io::Error::other(StatusUnreadable(error)))?;
        if !index_exposes_changes(self.clone, end)
            .map_err(|error| io::Error::other(StatusUnreadable(error)))?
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
            if let Some(ignored) = row.strip_prefix(b"!! ") {
                if output_only
                    || (target.is_none() && ignored_modules(row).is_some())
                    || ignored_lease(self.clone, ignored)?
                {
                    continue;
                }
            }
            if let Some(ignored) = row
                .strip_prefix(b"!! ")
                .and_then(|row| row.strip_suffix(b"/"))
            {
                if nested.iter().any(|path| {
                    path.strip_prefix(self.clone)
                        .is_ok_and(|relative| relative.as_os_str().as_bytes() == ignored)
                }) {
                    continue;
                }
            }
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
        if target.is_none() {
            if crate::hand_writer_output::pending(self.clone)?.is_some() {
                return Err(io::Error::other("parked hand-writer output retained"));
            }
            if checkout_target_paths(self.clone).any(|(relative, _)| !projected.contains(&relative))
            {
                return Err(io::Error::other("Cargo cache retained"));
            }
        }
        Ok(())
    }

    /// Verify nested source with the same Git, project and process authority as the outer clone.
    fn verify_nested(&self, repo: &Path, nested: &[PathBuf]) -> io::Result<()> {
        let cleanup = self.pass.cleanup;
        cleanup.directory_metadata(self.root, repo)?;
        let proof = CloneProof::new(self.pass, self.root, repo)?;
        proof.finished()?;
        proof.policy(repo)?;
        proof.clean(None, false, nested)?;
        for (relative, _) in checkout_target_paths(repo) {
            proof.cache(relative)?;
        }
        published(repo, cleanup.end)?;
        proof.unchanged()?;
        cleanup.check_use(repo)
    }

    /// Finish an output rename only after checking current project and drive protection.
    pub(super) fn recover_output(
        &self,
        original: &Path,
        parked: &Path,
        report: &mut Report,
    ) -> io::Result<()> {
        let cleanup = self.pass.cleanup;
        let policy = self.policy(original)?;
        let meta = cleanup.directory_metadata(self.root, parked)?;
        let mut nested = Vec::new();
        let bytes = cleanup.scan_tree(parked, None, &policy, true, &mut nested, Some(&meta))?;
        if !nested.is_empty() {
            return Err(io::Error::other("nested Git repository retained"));
        }
        super::idle::require_drive_size(crate::disk_runtime::disk_space(self.clone))?;
        cleanup.remove(
            self.root,
            parked,
            self.clone,
            &meta,
            bytes,
            (
                self.pass.apply,
                "hand-writer-output-recovery",
                Some(original),
            ),
            || {
                self.unchanged()?;
                checkout_leases(std::iter::once(self.clone))
            },
            report,
        )?;
        Ok(())
    }

    /// Run the ordered gates before measuring, then refresh authority beside unlink.
    pub(super) fn reap(
        &self,
        path: &Path,
        target: Option<&str>,
        idle: bool,
        finished: bool,
        report: &mut Report,
    ) -> io::Result<()> {
        let cleanup = self.pass.cleanup;
        let meta = cleanup.directory_metadata(self.root, path)?;
        let git = self.clone.join(".git");
        let own_git = target.is_none().then_some(git.as_path());
        let policy = self.policy(path)?;
        let mut nested = Vec::new();
        let scanned = cleanup.scan_tree(path, own_git, &policy, false, &mut nested, Some(&meta));
        for entry in &nested {
            if !report
                .automatic
                .nested
                .iter()
                .any(|path| path == &entry.to_string_lossy())
            {
                report
                    .automatic
                    .nested
                    .push(entry.to_string_lossy().into_owned());
            }
        }
        scanned?;
        for repo in &nested {
            if let Err(error) = self.verify_nested(repo, &nested) {
                keep(report, repo, error);
                return Err(io::Error::other("nested Git repository retained"));
            }
        }
        self.clean(target, idle, &nested)?;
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
        let newest = match self.newest.get() {
            Some(newest) => newest,
            None => newest_change(cleanup, self.clone)?,
        };
        self.newest.set(Some(newest));
        let output = target.map(|_| finished);
        require_age(cleanup, self.clone, output, newest, self.pass.now)?;
        let initial_scope = if idle || self.default_branch.get() {
            self.clone
        } else {
            path
        };
        cleanup.check_use(initial_scope)?;
        let mut measured = Vec::new();
        let bytes = cleanup.scan_tree(path, own_git, &policy, true, &mut measured, Some(&meta))?;
        same_nested(&mut nested, &mut measured)?;
        let rule = match target {
            Some(_) if idle => "idle-build-output",
            Some(_) => "finished-cargo-target",
            None => "finished-hand-writer-clone",
        };
        let mut nested_fault = None;
        let result = cleanup.remove(
            self.root,
            path,
            self.clone,
            &meta,
            bytes,
            (self.pass.apply, rule, target.map(|_| path)),
            || {
                if !idle {
                    self.finished()?;
                }
                let mut refreshed = Vec::new();
                cleanup.scan_tree(
                    path,
                    own_git,
                    &self.policy(path)?,
                    false,
                    &mut refreshed,
                    Some(&meta),
                )?;
                same_nested(&mut nested, &mut refreshed)?;
                for repo in &refreshed {
                    self.verify_nested(repo, &refreshed).map_err(|error| {
                        nested_fault = Some((repo.clone(), error));
                        io::Error::other("nested Git repository retained")
                    })?;
                }
                self.clean(target, idle, &refreshed)?;
                self.caches_cleared(target, &projected)?;
                published(self.clone, cleanup.end)?;
                self.unchanged()?;
                let scope = self.clone;
                if scope != path && self.pass.apply {
                    cleanup.refresh_ownership(scope)?;
                }
                cleanup.check_use(scope)?;
                // A scan before acquisition sees producers' descriptors without
                // mistaking this reaper's own cache locks for producer references.
                let leases = checkout_leases(
                    std::iter::once(self.clone).chain(refreshed.iter().map(PathBuf::as_path)),
                )?;
                // A build that wrote since the first look keeps what it wrote.
                cleanup.directory_metadata(self.root, self.clone)?;
                let newest = newest_change(cleanup, self.clone)?;
                require_age(cleanup, self.clone, output, newest, self.pass.now)?;
                Ok(leases)
            },
            report,
        );
        if let Some((repo, error)) = nested_fault {
            keep(report, &repo, error);
        }
        result.map(drop)
    }
}

/// Require an origin with a remote host rather than a local Git source.
pub(super) fn require_hosted(clone: &Path, origin: &[u8]) -> io::Result<()> {
    let destination = crate::lane_repo::parse_at(clone, &String::from_utf8_lossy(origin))
        .ok_or_else(|| io::Error::other("origin repository identity unavailable"))?;
    if destination.host.is_empty() {
        return Err(io::Error::other(sweep_facts::NoHostedOrigin));
    }
    Ok(())
}

/// Require the site list in addition to the project names built into cleanup.
pub(super) fn project_policy(pass: &Pass<'_>) -> io::Result<Policy> {
    pass.config
        .ok_or_else(|| io::Error::other("site config directory unavailable"))
        .and_then(Policy::load_required)
        .map_err(|error| unavailable("project protection unavailable", error))
}

/// Refuse changes to the repository boundaries observed before measurement.
fn same_nested(a: &mut [PathBuf], b: &mut [PathBuf]) -> io::Result<()> {
    a.sort_unstable();
    b.sort_unstable();
    if a != b {
        return Err(io::Error::other("nested Git repository layout changed"));
    }
    Ok(())
}
