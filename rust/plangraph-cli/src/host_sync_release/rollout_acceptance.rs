//! Bind and check acceptance evidence for the currently activated release.
use super::super::{acceptance, object_id, restart_plan, stamp_path, state_path, Env, Readback};
use super::{cli::configured_rollout, readback, receipt, Config, Cycle};
use pg_worker_core::redact;
use serde_json::Value;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};

/// A locally verified release receipt and the files that pin its activation.
pub(crate) struct AcceptanceReceipt {
    pub id: String,
    pub activated_at_ms: u64,
    revision: String,
    marker: PathBuf,
    stamp: PathBuf,
    published: u64,
    installed: u64,
    lock: PathBuf,
}

impl AcceptanceReceipt {
    /// Recheck only small publication files while Keeper holds the write lock.
    pub fn current(&self) -> bool {
        let Ok(lock) = File::open(&self.lock) else {
            return false;
        };
        lock.try_lock_shared().is_ok()
            && modified(&self.stamp) == Some(self.installed)
            && modified(&self.marker) == Some(self.published)
            && fs::read_to_string(&self.marker).ok().as_deref() == Some(&self.revision)
    }
}

fn modified(path: &Path) -> Option<u64> {
    restart_plan::modified_ms(&File::open(path).ok()?).ok()
}

/// Bind an authenticated local fleet receipt to the published activation that produced it.
pub(crate) fn acceptance_receipt(
    repository: &str,
    computer: &str,
    receipt: &serde_json::Value,
) -> Option<AcceptanceReceipt> {
    let env = Env::from_process();
    let home = env.home.as_deref()?;
    let config = configured_rollout(home).ok()?;
    receipt_for(home, &config, repository, computer, receipt)
}

/// Bind the declared receipt to exactly one local install stamp and the publishing host.
fn receipt_for(
    home: &Path,
    config: &Config,
    repository: &str,
    computer: &str,
    receipt: &Value,
) -> Option<AcceptanceReceipt> {
    if !config.github_repo.eq_ignore_ascii_case(repository) || config.host != computer {
        return None;
    }
    let revision = receipt["revision"].as_str().filter(|sha| object_id(sha))?;
    let installed = receipt["installed_at_ms"].as_u64()?;
    let marker = config
        .shared_dir()
        .join(format!("{revision}.{computer}.good"));
    let published = modified(&marker)?;
    let state = state_path(home);
    let mut stamps = [false, true]
        .map(|keeper| stamp_path(&state, keeper))
        .into_iter()
        .filter(|stamp| modified(stamp) == Some(installed));
    let stamp = stamps.next()?;
    if stamps.next().is_some() {
        return None;
    }
    let observed = AcceptanceReceipt {
        id: acceptance::activation_id(published, installed),
        activated_at_ms: published.max(installed),
        revision: revision.into(),
        marker,
        stamp,
        published,
        installed,
        lock: state.join("release-install.lock"),
    };
    observed.current().then_some(observed)
}

impl Cycle<'_> {
    /// Run due checks against a verified release and its published activation.
    pub(super) fn check_acceptance(&self, receipt: &serde_json::Value) {
        if let Err(error) = acceptance::tick(
            self.home,
            &self.config.repo,
            &self.config.shared_dir(),
            &self.config.github_repo,
            &self.config.host,
            receipt,
            None,
        ) {
            eprintln!("WAIT host-sync acceptance: {}", redact::redact(&error));
        }
    }

    /// A candidate gate can defer installation while the current release's watch progresses.
    pub(super) fn check_installed_acceptance(&self, active: &str, shared: &Path) {
        if !receipt(shared, active, &self.config.host).unwrap_or(false) {
            return;
        }
        match readback(
            &self.config.repo,
            active,
            self.home,
            self.config.with_keeper_backup,
            Readback::Artifacts,
        ) {
            Ok(receipt) => self.check_acceptance(&receipt),
            Err(error) => eprintln!(
                "WAIT host-sync acceptance: {}",
                redact::redact(&error.to_string())
            ),
        }
    }
}

#[cfg(test)]
#[test]
/// The local activation stops counting when the publication changes or installation is locked.
fn close_proof_regression_local_activation_is_rechecked() {
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let config: Config = serde_json::from_value(json!({
        "repo": home.path(), "shared_state": home.path(),
        "github_repo": "fixture/repo", "host": "node-a", "canary": "node-a",
        "whoami": ["fixture", "whoami"], "spawn": ["fixture", "--dry-run"],
    }))
    .unwrap();
    let state = state_path(home.path());
    fs::create_dir_all(&state).unwrap();
    let lock = File::create(state.join("release-install.lock")).unwrap();
    let stamp = stamp_path(&state, false);
    fs::write(&stamp, "installed tree").unwrap();
    let revision = "a".repeat(40);
    fs::create_dir(config.shared_dir()).unwrap();
    let marker = config.shared_dir().join(format!("{revision}.node-a.good"));
    fs::write(&marker, &revision).unwrap();
    let installed = modified(&stamp).unwrap();
    let published = modified(&marker).unwrap();
    let receipt = json!({"revision": revision, "installed_at_ms": installed});
    assert!(receipt_for(home.path(), &config, "fixture/repo", "node-b", &receipt).is_none());
    let observed = receipt_for(home.path(), &config, "fixture/repo", "node-a", &receipt).unwrap();
    assert_eq!(observed.id, acceptance::activation_id(published, installed));
    assert!(observed.current());
    lock.lock().unwrap();
    assert!(!observed.current());
    lock.unlock().unwrap();
    fs::write(marker, "changed publication").unwrap();
    assert!(!observed.current());
}
