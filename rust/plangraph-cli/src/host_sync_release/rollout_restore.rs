//! Durable restore set for a host release cycle.
#[cfg(unix)]
use super::super::unit_files::restore_unit_link;
#[cfg(unix)]
use super::super::unit_files::unit_destination;
use super::super::units::{restore_activation, UndoActivation};
use super::{git, health_checks::command, recovery_receipt, stamp_path, state_path, Config};
use crate::atomic;
use pg_worker_core::run::record_io::create_private_dir;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize)]
struct FileBackup {
    target: PathBuf,
    copy: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link: Option<PathBuf>,
}

#[derive(Default, Deserialize, Serialize)]
enum Completion {
    #[default]
    Legacy,
    Manual,
    Rollout(PathBuf),
}

#[derive(Deserialize, Serialize)]
pub(in crate::host_sync::release) struct Snapshot {
    path: PathBuf,
    repo: PathBuf,
    base: String,
    sha: String,
    files: Vec<FileBackup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings: Option<super::super::claude_hooks::SettingsUndo>,
    reload: bool,
    #[serde(default)]
    activation: Vec<UndoActivation>,
    #[serde(default)]
    restore_profile: bool,
    #[serde(default)]
    completion: Completion,
    #[serde(skip)]
    progress_unknown: bool,
}

impl Snapshot {
    /// Match the existing journal to the exact checkout transition.
    pub(in crate::host_sync::release) fn verify_candidate(
        &self,
        repo: &Path,
        base: &str,
        candidate: &str,
    ) -> io::Result<()> {
        if self.repo != repo
            || self.base != base
            || self.sha != candidate
            || git(repo, &["rev-parse", "HEAD"])? != base
        {
            return Err(io::Error::other(
                "candidate activation does not match the restore journal",
            ));
        }
        Ok(())
    }

    /// Refresh rollback state from the journal after the staged CLI's return.
    pub(in crate::host_sync::release) fn after_candidate<T>(
        &mut self,
        activation: io::Result<T>,
    ) -> io::Result<T> {
        match Self::load(&self.path).and_then(|journal| self.match_progress(journal)) {
            Ok(progress) => {
                *self = progress;
                activation
            }
            Err(error) => {
                let mirror = Self::load_from(&self.path, &self.directory().join("progress.json"))
                    .and_then(|journal| self.match_progress(journal));
                let error = match mirror {
                    Ok(progress) => {
                        *self = progress;
                        error
                    }
                    Err(mirror) => {
                        self.progress_unknown = true;
                        format!("{error}; recovery journal: {mirror}")
                    }
                };
                Err(io::Error::other(match activation {
                    Ok(_) => format!("candidate restore journal: {error}"),
                    Err(activation) => format!("{activation}; candidate restore journal: {error}"),
                }))
            }
        }
    }

    /// Keep recovery progress bound to the transaction started by the parent.
    fn match_progress(&self, journal: Option<Self>) -> Result<Self, String> {
        journal
            .filter(|saved| {
                saved.repo == self.repo && saved.sha == self.sha && saved.base == self.base
            })
            .ok_or_else(|| "candidate activation lost its restore journal".into())
    }

    /// Record the checkout and all files that can change before advancing main.
    pub(super) fn start(
        path: &Path,
        config: &Config,
        home: &Path,
        base: &str,
        sha: &str,
        receipt: &Path,
    ) -> Result<Self, String> {
        Self::start_release(
            path,
            &config.repo,
            home,
            config.with_keeper_backup,
            base,
            sha,
            Some(receipt),
        )
    }

    /// Capture the release stamp and any units the activation will change.
    pub(in crate::host_sync::release) fn start_release(
        path: &Path,
        repo: &Path,
        home: &Path,
        keeper: bool,
        base: &str,
        sha: &str,
        rollout: Option<&Path>,
    ) -> Result<Self, String> {
        let completion = rollout.map_or(Completion::Manual, |receipt| {
            Completion::Rollout(receipt.into())
        });
        let mut snapshot = Self {
            path: path.into(),
            repo: repo.canonicalize().map_err(|e| e.to_string())?,
            base: base.into(),
            sha: sha.into(),
            files: Vec::new(),
            settings: None,
            reload: false,
            activation: Vec::new(),
            restore_profile: false,
            completion,
            progress_unknown: false,
        };
        let dir = snapshot.directory();
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        create_private_dir(&dir).map_err(|e| e.to_string())?;
        let state = state_path(home);
        let stamp = stamp_path(&state, keeper);
        for path in [stamp.clone(), stamp.with_extension("json")] {
            let backup = snapshot.backup(path)?;
            snapshot.files.push(backup);
        }
        snapshot.save()?;
        Ok(snapshot)
    }

    /// Read the interrupted transaction, binding it to this private journal path.
    pub(in crate::host_sync::release) fn load(path: &Path) -> Result<Option<Self>, String> {
        Self::load_from(path, path)
    }

    /// Read a journal copy while checking its original transaction path.
    fn load_from(path: &Path, source: &Path) -> Result<Option<Self>, String> {
        atomic::regular(source).map_err(|e| e.to_string())?;
        let file = match File::open(source) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let snapshot: Self = serde_json::from_reader(file).map_err(|e| e.to_string())?;
        if snapshot.path != path
            || !super::super::object_id(&snapshot.sha)
            || !super::super::object_id(&snapshot.base)
        {
            return Err("invalid host rollout restore journal".into());
        }
        Ok(Some(snapshot))
    }

    /// The release revision described by this transaction.
    pub(super) fn sha(&self) -> &str {
        &self.sha
    }

    /// Check the operation's publication record before deciding whether to restore its files.
    pub(in crate::host_sync::release) fn published(
        &self,
        repo: &Path,
        legacy: impl FnOnce(&str) -> bool,
    ) -> Result<bool, String> {
        self.verify_checkout(repo)?;
        Ok(match &self.completion {
            Completion::Legacy => legacy(&self.sha),
            Completion::Manual => false,
            Completion::Rollout(path) => recovery_receipt(path, &self.sha),
        })
    }

    /// Bind recovery to the checkout captured by the journal.
    fn verify_checkout(&self, repo: &Path) -> Result<(), String> {
        if repo.canonicalize().map_err(|e| e.to_string())? != self.repo {
            return Err("restore journal belongs to a different checkout".into());
        }
        Ok(())
    }

    /// Capture every binary the candidate installer can create or replace.
    pub(in crate::host_sync::release) fn capture_binaries(
        &mut self,
        bin: &Path,
        names: &[String],
    ) -> Result<(), String> {
        let mut paths = Vec::new();
        for name in names {
            if Path::new(name).file_name() != Some(OsStr::new(name)) {
                return Err("invalid candidate binary name".into());
            }
            paths.push(bin.join(name));
        }
        self.capture_paths(&paths)
    }

    /// Save the original files before publishing any candidate executable.
    pub(in crate::host_sync::release) fn capture_paths(
        &mut self,
        paths: &[PathBuf],
    ) -> Result<(), String> {
        for path in paths {
            if !self.files.iter().any(|backup| backup.target == *path) {
                let backup = self.backup(path.clone())?;
                self.files.push(backup);
            }
        }
        self.save()
    }

    /// Save the legacy file backup and the command-aware undo in the same journal write.
    pub(in crate::host_sync::release) fn capture_settings(
        &mut self,
        settings: super::super::claude_hooks::SettingsUndo,
    ) -> Result<(), String> {
        let path = settings.path();
        if let Some(backup) = self.files.iter().find(|backup| backup.target == path) {
            settings
                .check_backup(backup.copy.as_deref())
                .map_err(|e| e.to_string())?;
        } else {
            let backup = self.backup(path.to_path_buf())?;
            settings
                .check_backup(backup.copy.as_deref())
                .map_err(|e| e.to_string())?;
            self.files.push(backup);
        }
        self.settings = Some(settings);
        self.save()
    }

    /// Mark a profile projection before writing files or restarting workers.
    pub(in crate::host_sync::release) fn capture_profile(
        &mut self,
        paths: &[PathBuf],
    ) -> Result<(), String> {
        self.restore_profile = true;
        self.capture_paths(paths)
    }

    /// Capture unit definitions before writing them and reload when rolling back.
    pub(in crate::host_sync::release) fn capture_unit_files(
        &mut self,
        paths: &[PathBuf],
    ) -> io::Result<()> {
        self.reload = true;
        #[cfg(unix)]
        for path in paths {
            if !self.files.iter().any(|backup| &backup.target == path)
                && unit_destination(path)?.is_some_and(|metadata| metadata.is_symlink())
            {
                self.files.push(FileBackup {
                    target: path.clone(),
                    copy: None,
                    link: Some(fs::read_link(path)?),
                });
            }
        }
        self.capture_paths(paths).map_err(io::Error::other)
    }

    /// Record how to undo a new start or enable before contacting systemd.
    pub(in crate::host_sync::release) fn capture_activation(
        &mut self,
        change: UndoActivation,
    ) -> io::Result<()> {
        self.activation.push(change);
        self.save().map_err(io::Error::other)
    }

    /// Roll the pinned checkout and each captured file back, keeping the journal on any failure.
    pub(super) fn restore(&self, config: &Config, home: &Path) -> Result<(), String> {
        self.restore_release(&config.repo, home)
    }

    /// Roll back the checkout, published files and projections from one activation attempt.
    pub(in crate::host_sync::release) fn restore_release(
        &self,
        repo: &Path,
        home: &Path,
    ) -> Result<(), String> {
        self.restore_with(
            repo,
            home,
            crate::host_sync::host_profile::restore_projection,
        )
    }

    /// Restore the captured files before refreshing any active unit environment.
    fn restore_with(
        &self,
        repo: &Path,
        home: &Path,
        restore_profile: impl FnOnce() -> io::Result<()>,
    ) -> Result<(), String> {
        self.verify_checkout(repo)?;
        let current = git(&self.repo, &["rev-parse", "HEAD"]).map_err(|e| e.to_string())?;
        if current == self.sha {
            git(&self.repo, &["reset", "--keep", &self.base]).map_err(|e| e.to_string())?;
        } else if current != self.base {
            return Err("checkout moved outside the host rollout transaction".into());
        }
        restore_activation(&self.activation).map_err(|error| error.to_string())?;
        let settings_result = self.settings.as_ref().map_or(Ok(()), |settings| {
            settings.restore().map_err(|error| error.to_string())
        });
        for backup in &self.files {
            if self
                .settings
                .as_ref()
                .is_some_and(|settings| settings.path() == backup.target)
            {
                continue;
            }
            if let Some(link) = &backup.link {
                #[cfg(not(unix))]
                return Err(format!(
                    "unit link restore is unsupported: {}",
                    link.display()
                ));
                #[cfg(unix)]
                {
                    restore_unit_link(&backup.target, link).map_err(|error| error.to_string())?;
                    continue;
                }
            }
            if let Some(copy) = &backup.copy {
                replace(copy, &backup.target)?;
            } else {
                remove(&backup.target)?;
            }
        }
        if self.restore_profile {
            restore_profile().map_err(|error| error.to_string())?;
        } else if self.reload {
            reload(&self.repo)?;
        }
        super::super::projections::refresh(home).map_err(|e| e.to_string())?;
        settings_result
    }

    /// Remove the journal before removing the copies it references.
    pub(in crate::host_sync::release) fn finish(&self) -> Result<(), String> {
        if self.progress_unknown {
            return Err(
                "retained rollout backups because candidate progress could not be verified".into(),
            );
        }
        remove(&self.path)?;
        match fs::remove_dir_all(self.directory()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Private backup directory adjacent to the transaction record.
    fn directory(&self) -> PathBuf {
        self.path.with_extension("files")
    }

    /// Capture a file or its absence, without following a symlink.
    fn backup(&self, target: PathBuf) -> Result<FileBackup, String> {
        atomic::regular(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        let backup = self.directory().join(self.files.len().to_string());
        let copy = match atomic::copy(&target, &backup) {
            Ok(()) => Some(backup),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.to_string()),
        };
        Ok(FileBackup {
            target,
            copy,
            link: None,
        })
    }

    /// Persist the complete restore record before replacing its target files.
    fn save(&self) -> Result<(), String> {
        let json = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        atomic::write(&self.directory().join("progress.json"), &json).map_err(|e| e.to_string())?;
        atomic::write(&self.path, &json).map_err(|e| e.to_string())
    }
}

/// Resolve the user service directory under the same XDG root systemd reads.
pub(in crate::host_sync::release) fn unit_dir(home: &Path) -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map_or_else(|| home.join(".config"), PathBuf::from)
        .join("systemd/user")
}

/// Copy bytes and mode into a same-directory staging file, then replace the name.
fn replace(from: &Path, to: &Path) -> Result<(), String> {
    atomic::copy(from, to).map_err(|e| e.to_string())
}

/// Remove a file when present.
fn remove(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// Reload unit definitions without restarting a user service.
fn reload(repo: &Path) -> Result<(), String> {
    command(repo, OsStr::new("systemctl"), &["--user", "daemon-reload"]).map(|_| ())
}

/// An interrupted activation restores the old environment before reloading active units.
#[test]
fn profile_rollback_restores_generated_files_before_restarting_units() {
    use crate::host_sync::host_profile::projection_paths;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |args: &[&str]| {
        let out = pg_worker_core::git_test_support::command(root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    run(&["init", "-q"]);
    run(&["commit", "--allow-empty", "-qm", "before"]);
    let before = git(root, &["rev-parse", "HEAD"]).unwrap();
    run(&["commit", "--allow-empty", "-qm", "after"]);
    let after = git(root, &["rev-parse", "HEAD"]).unwrap();
    let journal = root.join("journal.json");
    let paths = projection_paths(root);
    let previous = &paths[0];
    fs::create_dir_all(previous.parent().unwrap()).unwrap();
    fs::write(previous, "old").unwrap();
    let mut snapshot =
        Snapshot::start_release(&journal, root, root, false, &before, &after, None).unwrap();
    snapshot.capture_profile(&paths).unwrap();
    for path in &paths {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "new").unwrap();
    }
    let restored = Snapshot::load(&journal).unwrap().unwrap();
    let checked = std::cell::Cell::new(false);
    restored
        .restore_with(root, root, || {
            checked.set(true);
            assert_eq!(fs::read_to_string(previous).unwrap(), "old");
            assert!(paths.iter().skip(1).all(|path| !path.exists()));
            assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap(), before);
            Ok(())
        })
        .unwrap();
    assert!(checked.get());

    let mut restored = restored;
    let settings = root.join("settings.json");
    restored.settings = Some(
        serde_json::from_value(serde_json::json!({
            "path": settings, "before": null, "after": "{}", "command": {}
        }))
        .unwrap(),
    );
    fs::write(&settings, "{ edited").unwrap();
    fs::write(previous, "candidate").unwrap();
    let checked = std::cell::Cell::new(false);
    let error = restored
        .restore_with(root, root, || {
            checked.set(true);
            assert_eq!(fs::read_to_string(previous).unwrap(), "old");
            Ok(())
        })
        .unwrap_err();
    assert!(error.contains("invalid Claude user settings"), "{error}");
    assert!(checked.get());
    assert_eq!(fs::read_to_string(settings).unwrap(), "{ edited");
}

#[test]
/// A damaged primary journal keeps the activation error and restores the child's recorded writes.
fn candidate_failure_restores_progress_from_the_recovery_journal() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path();
    let run = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    run(&["init", "-q"]);
    run(&["commit", "--allow-empty", "-qm", "old release"]);
    let base = git(repo, &["rev-parse", "HEAD"]).unwrap();
    run(&["commit", "--allow-empty", "-qm", "candidate release"]);
    let candidate = git(repo, &["rev-parse", "HEAD"]).unwrap();
    run(&["reset", "--keep", &base]);
    let journal = repo.join("journal.json");
    let mut parent =
        Snapshot::start_release(&journal, repo, repo, false, &base, &candidate, None).unwrap();
    let mut child = Snapshot::load(&journal).unwrap().unwrap();
    let binary = repo.join("installed");
    fs::write(&binary, "old executable").unwrap();
    child.capture_paths(std::slice::from_ref(&binary)).unwrap();
    run(&["merge", "--ff-only", &candidate]);
    fs::write(&binary, "candidate executable").unwrap();
    fs::write(&journal, "{ corrupt").unwrap();
    let failure = parent
        .after_candidate::<()>(Err(io::Error::other("activation refused")))
        .unwrap_err();
    assert!(failure.to_string().contains("activation refused"));
    assert!(failure.to_string().contains("candidate restore journal"));
    parent.restore_release(repo, repo).unwrap();
    assert_eq!(git(repo, &["rev-parse", "HEAD"]).unwrap(), base);
    assert_eq!(fs::read_to_string(binary).unwrap(), "old executable");
}
