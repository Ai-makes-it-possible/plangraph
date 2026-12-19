//! Durable restore set for a host release cycle.
use super::{git, stamp_path, state_path, units, Config};
use crate::atomic;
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
}

#[derive(Deserialize, Serialize)]
pub(super) struct Snapshot {
    path: PathBuf,
    repo: PathBuf,
    base: String,
    sha: String,
    files: Vec<FileBackup>,
    reload: bool,
    #[serde(
        default,
        rename = "units_changed",
        skip_serializing_if = "Option::is_none"
    )]
    legacy_units_changed: Option<bool>,
    #[serde(default)]
    legacy_request_consumed: bool,
    #[serde(default)]
    restarted: Vec<String>,
    #[serde(default)]
    authorized_request: Option<String>,
    #[serde(default)]
    scheduled: Vec<TimerState>,
    #[serde(default)]
    pub(super) drop_ins: Vec<PathBuf>,
    #[serde(default)]
    restore_process_reader: bool,
}

#[derive(Deserialize, Serialize)]
struct TimerState {
    name: String,
    enabled: bool,
    active: bool,
}

impl Snapshot {
    /// Record the checkout and all files that can change before advancing main.
    pub(super) fn start(
        path: &Path,
        config: &Config,
        home: &Path,
        base: &str,
        sha: &str,
    ) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        let restore_process_reader =
            super::super::readback(&config.repo, base, home, config.with_keeper_backup, true)
                .is_ok_and(|receipt| receipt["process_reader_current"] == true);
        #[cfg(not(target_os = "linux"))]
        let restore_process_reader = false;
        let units = unit_dir(home);
        let plan = units::plan(&config.repo, sha, &config.units)?;
        let mut snapshot = Self {
            path: path.into(),
            repo: config.repo.canonicalize().map_err(|e| e.to_string())?,
            base: base.into(),
            sha: sha.into(),
            files: Vec::new(),
            reload: !config.units.is_empty(),
            legacy_units_changed: None,
            legacy_request_consumed: false,
            restarted: Vec::new(),
            authorized_request: None,
            scheduled: Vec::new(),
            drop_ins: units::drop_ins(&units, &config.units)?,
            restore_process_reader,
        };
        let dir = snapshot.directory();
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        let state = state_path(home);
        let stamp = stamp_path(&state, config.with_keeper_backup);
        let paths = [stamp.clone(), stamp.with_extension("json")]
            .into_iter()
            .chain(plan.files.keys().map(|name| units.join(name)))
            .chain(snapshot.drop_ins.clone())
            .chain(units::render_state(home, &config.units));
        for path in paths {
            snapshot.capture(path)?;
        }
        snapshot.save()?;
        Ok(snapshot)
    }

    /// Read the interrupted transaction, binding it to this private journal path.
    pub(super) fn load(path: &Path) -> Result<Option<Self>, String> {
        atomic::regular(path).map_err(|e| e.to_string())?;
        let file = match File::open(path) {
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

    /// Re-read changes the candidate persisted while the supervisor was waiting.
    pub(super) fn latest(&self) -> Result<Self, String> {
        Self::load(&self.path)?.ok_or_else(|| "rollout restore journal disappeared".into())
    }

    /// Bind the candidate's activation request to the live rollout journal.
    pub(super) fn matches_release(&self, repo: &Path, sha: &str) -> bool {
        self.sha == sha && repo.canonicalize().is_ok_and(|repo| repo == self.repo)
    }

    /// Capture every binary the candidate installer can create or replace.
    pub(super) fn capture_binaries(&mut self, bin: &Path, names: &[String]) -> Result<(), String> {
        for name in names {
            if Path::new(name).file_name() != Some(OsStr::new(name)) {
                return Err("invalid candidate binary name".into());
            }
            self.capture(bin.join(name))?;
        }
        self.save()
    }

    /// Bind one invocation to the exact supervisor request, including its random nonce.
    pub(super) fn authorize(&mut self, request: &[u8]) -> Result<(), String> {
        self.authorized_request = Some(crate::deploy_manifest::stamp::sha256_bytes(request));
        self.save()
    }

    /// Consume the authorization before acting on its configuration.
    pub(super) fn consume(&mut self, request: &[u8]) -> Result<(), String> {
        let digest = crate::deploy_manifest::stamp::sha256_bytes(request);
        if self.authorized_request.as_deref() != Some(digest.as_str()) {
            return Err("candidate activation request is not authorized by the supervisor".into());
        }
        self.authorized_request = None;
        self.save()
    }

    /// Admit the previous Linux supervisor once, using its backed-up executable as identity.
    #[cfg(target_os = "linux")]
    pub(super) fn consume_legacy(&mut self, cli: &Path) -> Result<(), String> {
        use crate::deploy_manifest::stamp::sha256_file;
        let refused = "legacy candidate activation request is not authorized by the supervisor";
        // Nonce-less supervisors always journaled units_changed, with either rollback intent.
        if !self.legacy() || self.legacy_request_consumed || self.authorized_request.is_some() {
            return Err(refused.into());
        }
        let previous = self
            .files
            .iter()
            .find(|file| file.target == cli)
            .and_then(|file| file.copy.as_deref())
            .ok_or(refused)?;
        // SAFETY: getppid takes no pointers and returns the calling process's parent ID.
        let parent = unsafe { libc::getppid() };
        let running = PathBuf::from(format!("/proc/{parent}/exe"));
        let previous = sha256_file(previous).map_err(|_| refused)?;
        if sha256_file(&running).as_deref() != Ok(previous.as_str()) {
            return Err(refused.into());
        }
        // Preserve the previous supervisor's rollback intent when recording consumption.
        self.legacy_request_consumed = true;
        self.save()
    }

    /// Older supervisors journal only the configured units and cannot restore timer schedules.
    pub(super) fn legacy(&self) -> bool {
        self.legacy_units_changed.is_some()
    }

    /// Persist intent before changing one service so recovery can undo an interrupted restart.
    pub(super) fn record_restart(&mut self, name: &str) -> Result<(), String> {
        self.restarted.push(name.into());
        self.save()
    }

    /// Enable a scheduled companion after health passes and save its previous manager state.
    pub(super) fn enable_timer(&mut self, name: &str) -> Result<(), String> {
        let state = TimerState {
            name: name.into(),
            enabled: units::systemctl(&self.repo, &["is-enabled", "--quiet", name]).is_ok(),
            active: units::systemctl(&self.repo, &["is-active", "--quiet", name]).is_ok(),
        };
        self.scheduled.push(state);
        self.save()?;
        units::systemctl(&self.repo, &["enable", "--now", name])
    }

    /// Roll the pinned checkout and each captured file back, keeping the journal on any failure.
    pub(super) fn restore(&self, config: &Config, home: &Path) -> Result<(), String> {
        if config.repo.canonicalize().map_err(|e| e.to_string())? != self.repo {
            return Err("restore journal belongs to a different checkout".into());
        }
        let directory = unit_dir(home);
        let existed = |name: &str| {
            self.files
                .iter()
                .any(|file| file.target == directory.join(name) && file.copy.is_some())
        };
        let restarted = if self.legacy_units_changed == Some(true) {
            // An interrupted older rollout recorded only the intent to touch all services.
            units::reload(&self.repo)?;
            &config.units
        } else {
            &self.restarted
        };
        let stopped = (|| {
            for timer in &self.scheduled {
                if !timer.active {
                    units::systemctl(&self.repo, &["stop", &timer.name])?;
                }
                if !timer.enabled {
                    units::systemctl(&self.repo, &["disable", &timer.name])?;
                }
            }
            units::control(
                &self.repo,
                "stop",
                restarted.iter().map(String::as_str).filter(|name| {
                    name.ends_with(".service") && !existed(name) && directory.join(name).is_file()
                }),
            )
        })();
        let current = git(&self.repo, &["rev-parse", "HEAD"]).map_err(|e| e.to_string())?;
        if current == self.sha {
            git(&self.repo, &["reset", "--keep", &self.base]).map_err(|e| e.to_string())?;
        } else if current != self.base {
            return Err("checkout moved outside the host rollout transaction".into());
        }
        for backup in &self.files {
            if let Some(copy) = &backup.copy {
                replace(copy, &backup.target)?;
            } else {
                remove(&backup.target)?;
            }
        }
        #[cfg(target_os = "linux")]
        if self.restore_process_reader {
            super::super::process_reader::promote(&self.repo, home)
                .map_err(|error| error.to_string())?;
        }
        super::super::projections::refresh(&self.repo, home).map_err(|e| e.to_string())?;
        if self.reload {
            units::reload(&self.repo)?;
        }
        if !restarted.is_empty() {
            units::control(
                &self.repo,
                "restart",
                restarted
                    .iter()
                    .map(String::as_str)
                    .filter(|name| name.ends_with(".service") && existed(name)),
            )?;
        }
        stopped
    }

    /// Remove the journal before removing the copies it references.
    pub(super) fn finish(&self) -> Result<(), String> {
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
    fn capture(&mut self, target: PathBuf) -> Result<(), String> {
        atomic::regular(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        let backup = self.directory().join(self.files.len().to_string());
        let copy = match atomic::copy(&target, &backup) {
            Ok(()) => Some(backup),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.to_string()),
        };
        self.files.push(FileBackup { target, copy });
        Ok(())
    }

    /// Persist the complete restore record before replacing its target files.
    fn save(&self) -> Result<(), String> {
        let json = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        atomic::write(&self.path, &json).map_err(|e| e.to_string())
    }
}

/// Resolve the user service directory under the same XDG root systemd reads.
pub(super) fn unit_dir(home: &Path) -> PathBuf {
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
