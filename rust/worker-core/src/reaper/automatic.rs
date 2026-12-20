//! Automatic cleanup of finished checkouts and their reproducible build output.
use crate::{
    cargo_cache, cargo_pool_trim, cleanup_policy,
    disk_hygiene::{Guards, Report},
    disk_runtime, host_command,
    main_target::GitMarkers,
    reap_journal,
    sweep_facts::{self, Pull, UnitRef},
    workspace_resolver,
};
use std::{
    env, fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[path = "hand_writer.rs"]
mod hand_writer;
#[cfg(test)]
#[path = "automatic_tests.rs"]
mod tests;

const ROOTS: &str = "PLANGRAPH_HAND_WRITER_ROOTS";
pub(crate) const CARGO_TARGETS: &[&str] = &["target", "rust/target", "rust/worker/target"];
type PullReader<'a> = dyn Fn(&Path, &str) -> io::Result<Vec<Pull>> + 'a;

/// Limit a pressure-triggered pass to cache directories.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    ClonesAndTargets,
    TargetsOnly,
}

/// Reap hand writer data under configured roots and report each decision.
pub fn reap_hand_writers(mode: Mode) -> io::Result<Report> {
    let roots = hand_writer_roots();
    if roots.is_empty() {
        return Ok(Report::default());
    }
    with_cleanup(Duration::from_secs(600), |cleanup, report| {
        cleanup.hand_writers(&roots, mode, &sweep_facts::origin_branch_pulls, report);
    })
}

/// Read the same site root list for maintenance and disk-pressure passes.
pub(crate) fn hand_writer_roots() -> Vec<PathBuf> {
    crate::work_disks::configured_list(env::var_os(ROOTS).as_deref()).unwrap_or_default()
}

/// Serialize concurrent sweeps and load the site's existing pin, run and unit evidence.
pub(crate) fn with_cleanup(
    budget: Duration,
    inspect: impl FnOnce(&Cleanup<'_>, &mut Report),
) -> io::Result<Report> {
    let end = Instant::now() + budget;
    let state = cleanup_policy::site_state()?;
    crate::run::record_io::ensure_private_dir(&state)?;
    let _lock = crate::lockfile::try_lock(&state.join("automatic-reap.lock"))
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("another automatic cleanup is running"))?;
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME unset"))?;
    let pins = env::var_os("PG_PINS")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/plangraph/pins.json"));
    let cleanup = Cleanup {
        state: &state,
        guards: Guards::load(&pins, &state)?,
        units: sweep_facts::unit_file_refs(&sweep_facts::systemd_user_dir()?, &home)?,
        end,
        in_use: &|path, end| {
            Ok(disk_runtime::hygiene_references(end)?
                .require_complete()?
                .blocks(path))
        },
    };
    let mut report = Report::default();
    inspect(&cleanup, &mut report);
    Ok(report)
}

pub(crate) struct Cleanup<'a> {
    pub(crate) state: &'a Path,
    pub(crate) guards: Guards,
    pub(crate) units: Vec<UnitRef>,
    pub(crate) end: Instant,
    pub(crate) in_use: &'a dyn Fn(&Path, Instant) -> io::Result<bool>,
}

impl Cleanup<'_> {
    /// Keep the outcome of each configured root, even if another root cannot be inspected.
    pub(crate) fn hand_writers(
        &self,
        roots: &[PathBuf],
        mode: Mode,
        pulls: &PullReader<'_>,
        report: &mut Report,
    ) {
        for root in roots {
            if let Err(error) = hand_writer::inspect_root(self, root, mode, pulls, report) {
                keep(report, root, error);
            }
        }
    }

    /// Accept an explicitly configured canonical root, never a filesystem root.
    pub(crate) fn root(&self, path: &Path) -> io::Result<PathBuf> {
        self.check_time()?;
        reject_protected(path)?;
        if !path.is_absolute() || path.parent().is_none() {
            return Err(io::Error::other("invalid cleanup root"));
        }
        reap_journal::directory(path)?;
        Ok(path.to_path_buf())
    }

    /// Check the owned, real directory and reject mounts anywhere in the deletion scope.
    fn directory(&self, root: &Path, path: &Path) -> io::Result<fs::Metadata> {
        self.check_time()?;
        reject_protected(path)?;
        let meta = fs::symlink_metadata(path)?;
        if path == root || !path.starts_with(root) || !meta.is_dir() || path.canonicalize()? != path
        {
            return Err(io::Error::other(
                "not a plain directory within the cleanup root",
            ));
        }
        if !crate::private_targets::owned(path)? {
            return Err(io::Error::other(
                "directory is not owned by the cleanup user",
            ));
        }
        cargo_pool_trim::mount_guard(root, path)?;
        cleanup_policy::Policy::load()?.check(path, None)?;
        Ok(meta)
    }

    /// Prevent an expired inspection from reaching a mutation.
    pub(crate) fn check_time(&self) -> io::Result<()> {
        if Instant::now() >= self.end {
            return Err(io::Error::other("cleanup budget exhausted"));
        }
        Ok(())
    }

    /// Protect paths referenced by local state, user units, or a live process.
    fn check_use(&self, path: &Path) -> io::Result<()> {
        self.check_time()?;
        if self.guards.protects(path)
            || !sweep_facts::unit_names(&self.units, path, path).is_empty()
        {
            return Err(io::Error::other(
                "pinned or referenced by a run or user unit",
            ));
        }
        if (self.in_use)(path, self.end)? {
            return Err(io::Error::other("in use by a live process"));
        }
        self.check_time()
    }

    /// Walk without following symlinks, refusing protected descendants and nested repositories.
    fn measure(&self, path: &Path, own_git: Option<&Path>) -> io::Result<u64> {
        let mut pending = vec![path.to_path_buf()];
        let mut bytes = 0u64;
        while let Some(directory) = pending.pop() {
            let mut markers = GitMarkers::default();
            for entry in fs::read_dir(&directory)? {
                self.check_time()?;
                let entry = entry?;
                let path = entry.path();
                reject_protected(&path)?;
                let meta = fs::symlink_metadata(&path)?;
                if own_git != Some(&path) {
                    markers.observe(&entry.file_name(), meta.file_type());
                }
                if meta.is_dir() {
                    pending.push(path);
                } else if meta.is_file() && meta.nlink() == 1 {
                    bytes = bytes.saturating_add(meta.blocks().saturating_mul(512));
                }
            }
            if own_git != Some(directory.as_path()) && markers.is_repository() {
                return Err(io::Error::other("nested Git repository"));
            }
        }
        Ok(bytes)
    }

    /// Reclaim the standard in-checkout targets that Git treats entirely as ignored output.
    pub(crate) fn checkout_targets(
        &self,
        checkout: &Path,
        repo: &Path,
        authorize: impl Fn() -> io::Result<()>,
        report: &mut Report,
    ) {
        for relative in CARGO_TARGETS {
            let path = checkout.join(relative);
            if path
                .symlink_metadata()
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
            {
                continue;
            }
            let check = || {
                authorize()?;
                let contents = git(
                    checkout,
                    &[
                        "ls-files",
                        "--cached",
                        "--others",
                        "--exclude-standard",
                        "-z",
                        "--",
                        relative,
                    ],
                    self.end,
                )?;
                if !contents.is_empty() {
                    return Err(io::Error::other(
                        "target contains tracked or non-ignored files",
                    ));
                }
                git(checkout, &["check-ignore", "-q", "--", relative], self.end)
                    .map_err(|_| io::Error::other("target is not Git-ignored"))?;
                Ok(())
            };
            if let Err(error) = self.target(checkout, &path, repo, false, check, report) {
                keep(report, &path, error);
            }
        }
    }

    /// Prove and remove a tagged cache; use the builder's lock if the cache is leased.
    pub(crate) fn target(
        &self,
        root: &Path,
        path: &Path,
        repo: &Path,
        managed: bool,
        authorize: impl Fn() -> io::Result<()>,
        report: &mut Report,
    ) -> io::Result<()> {
        let meta = self.directory(root, path)?;
        if !crate::private_targets::has_cache_tag(path) {
            return Err(io::Error::other("missing or invalid Cargo cache tag"));
        }
        let _lease = match cargo_cache::lease_lock_path(path)?.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound && !managed => None,
            _ => Some(
                cargo_cache::try_mounted_lease(path, true)?
                    .ok_or_else(|| io::Error::other("Cargo target is leased"))?,
            ),
        };
        authorize()?;
        let bytes = self.measure(path, None)?;
        self.remove(
            root,
            path,
            repo,
            &meta,
            bytes,
            "finished-cargo-target",
            || {
                if !crate::private_targets::has_cache_tag(path) {
                    return Err(io::Error::other("Cargo cache marker changed"));
                }
                authorize()
            },
            report,
        )
    }

    /// Use the journaled cleanup boundary and refresh process evidence immediately before unlink.
    #[allow(clippy::too_many_arguments)]
    fn remove(
        &self,
        root: &Path,
        path: &Path,
        repo: &Path,
        meta: &fs::Metadata,
        bytes: u64,
        rule: &str,
        authorize: impl FnOnce() -> io::Result<()>,
        report: &mut Report,
    ) -> io::Result<()> {
        let mut proof = Ok(());
        let removed = cargo_pool_trim::remove_guarded_if(
            root,
            path,
            true,
            (Some(repo), Some(self.state), rule),
            |resolved| {
                proof = (|| {
                    if resolved != path
                        || crate::main_target::file_identity(&self.directory(root, path)?)
                            != crate::main_target::file_identity(meta)
                    {
                        return Err(io::Error::other("cleanup directory changed"));
                    }
                    authorize()?;
                    self.check_use(path)
                })();
                proof.is_ok()
            },
        )?;
        proof?;
        if removed {
            report
                .actions
                .push(format!("removed {} bytes={bytes}", path.display()));
            report.freed_bytes = report.freed_bytes.saturating_add(bytes);
        }
        Ok(())
    }
}

/// Honor the substring protection on both lookup paths and the contents of a removal tree.
fn reject_protected(path: &Path) -> io::Result<()> {
    let name = path.to_string_lossy().to_ascii_lowercase();
    if name.contains("basic-analysis") || name.contains("basic_analysis") {
        return Err(cleanup_policy::protected());
    }
    Ok(())
}

/// Keep untrusted command errors and filenames on one escaped log line through JSON serialization.
pub(crate) fn keep(report: &mut Report, path: &Path, error: io::Error) {
    report.skipped.push(format!("{}: {error}", path.display()));
}

/// Run an isolated Git probe with the pass deadline and without prompting for credentials.
fn git(path: &Path, args: &[&str], end: Instant) -> io::Result<String> {
    let mut command = workspace_resolver::git_command(path);
    let bytes =
        host_command::output_before(command.args(args), Duration::from_secs(30), Some(end))?;
    Ok(String::from_utf8(bytes)
        .map_err(io::Error::other)?
        .trim_end()
        .to_owned())
}
