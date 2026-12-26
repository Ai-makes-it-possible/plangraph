//! Install the programs the rollout canary compiled on a host that must not compile them.
use super::{
    claude_hooks, executable, plan, publish, ready_set_keep::ARG, rollout, state_path,
    BuildRelease, ReleaseReceipt, ReleaseStamp,
};
use crate::deploy_manifest::stamp::ArtifactRecord;
use crate::oversight;
use pg_worker_core::{
    host_command, host_projection,
    hosts::{host_row, Build, HostRegistry},
    redact,
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

#[path = "ready_set_format.rs"]
pub(super) mod format;
use format::{check_identity, Index, INDEX};

/// The rollout step that reports its own finding.
pub(super) const STEP: &str = "release-set";
/// One canary cycle at the 45 minute limit of its unit, and the timer ticks around it.
const ROLLOUT_TIME: Duration = Duration::from_secs(60 * 60);
const TRANSFER_TIME: Duration = Duration::from_secs(300);
/// Its age is how long this host has had no usable set; it is gone once one arrives.
const MARKER: &str = "release-set-wait";

/// The fleet registry this host reads.
fn registry_path(home: &Path) -> PathBuf {
    host_projection::config_dir(home).join("hosts.json")
}

/// The registry document, read leniently: an unrelated fault must not change how a host builds.
pub(super) fn registry(home: &Path) -> io::Result<Option<Value>> {
    let bytes = match fs::read(registry_path(home)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|_| {
        io::Error::other("hosts.json is not JSON; this host's build setting is unknown")
    })
}

/// Whether this host's registry row says `build = "receive"`; an unknown value is refused.
pub(super) fn receives(home: &Path) -> io::Result<bool> {
    let Some(registry) = registry(home)? else {
        return Ok(false);
    };
    let row = registry["self"]
        .as_str()
        .and_then(|own| host_row(&registry, own));
    match row.and_then(|row| row.get("build")) {
        None | Some(Value::Null) => Ok(false),
        Some(value) => match Build::deserialize(value) {
            Ok(Build::Receive) => Ok(true),
            Err(_) => Err(io::Error::other(
                "hosts.json: this host has an unknown build value; the only one is \"receive\"",
            )),
        },
    }
}

/// Stand before every compiler start of host sync.
pub(super) fn refuse_compile(home: &Path) -> io::Result<()> {
    if receives(home)? {
        return Err(io::Error::other(
            "this host has build = \"receive\" and never compiles a release",
        ));
    }
    Ok(())
}

/// Every program a release of `sha` installs: the marked ones and the hooks.
pub(super) fn programs(
    repo: &Path,
    sha: &str,
    home: &Path,
    keeper: bool,
) -> io::Result<Vec<plan::Binary>> {
    // A newer release may register hooks this CLI cannot read; its own plan judges them.
    let hooks = claude_hooks::required(repo, sha, home).unwrap_or_else(|error| {
        eprintln!("WARN cannot read the candidate's Claude hooks: {error}");
        BTreeMap::new()
    });
    claude_hooks::distinct(
        plan::marked_at(repo, sha, keeper)?
            .into_iter()
            .chain(hooks.into_values()),
    )
}

/// Why no set was taken.
enum Failure {
    /// The canary gave none; a rollout may still be producing it.
    Absent(String),
    /// What it gave, or what this host knows about it, cannot be installed.
    Wrong(String),
}

/// The host that asks, the computer it asks and the revision it wants.
pub(super) struct Wanted<'a> {
    pub(super) repo: &'a Path,
    pub(super) home: &'a Path,
    pub(super) host: &'a str,
    pub(super) canary: &'a str,
    pub(super) sha: &'a str,
    pub(super) keeper: bool,
}

/// A verified set held in a private directory until its activation ends.
pub(super) struct Set {
    directory: tempfile::TempDir,
    head: String,
    rust_tree: String,
    binaries: BTreeMap<String, ArtifactRecord>,
}

impl Set {
    /// Hand the set to the publisher that installs any build computer's programs.
    pub(super) fn release(&self) -> BuildRelease<'_> {
        BuildRelease::staged(
            self.directory.path(),
            receipt(&self.head, &self.rust_tree, self.binaries.clone()),
        )
    }
}

/// The receipt the canary's programs are published under.
fn receipt(
    head: &str,
    rust_tree: &str,
    binaries: BTreeMap<String, ArtifactRecord>,
) -> ReleaseReceipt {
    ReleaseReceipt {
        schema: 2,
        build_head: head.into(),
        activated_head: Some(head.into()),
        rust_tree: rust_tree.into(),
        binaries,
        units: Default::default(),
    }
}

impl Wanted<'_> {
    /// Fetch and verify the set. `None` while a rollout may still be producing it.
    pub(super) fn receive(&self) -> io::Result<Option<Set>> {
        match self.fetch() {
            Ok(set) => {
                settle(self.home, self.host, self.sha);
                Ok(Some(set))
            }
            Err(Failure::Absent(reason)) => self.wait(&reason).map(|()| None),
            Err(Failure::Wrong(reason)) => Err(self.refuse(&reason)),
        }
    }

    /// Say that the host waits. Past the time of a rollout the wait is a refusal with a finding.
    pub(super) fn wait(&self, reason: &str) -> io::Result<()> {
        let since = mark(self.home, MARKER)?;
        let (sha, canary) = (self.sha, self.canary);
        if since.elapsed().unwrap_or_default() < ROLLOUT_TIME {
            println!(
                "DEFER host-sync: waiting for the release set of {sha} from {canary}: {}",
                redact::redact(reason)
            );
            return Ok(());
        }
        Err(self.refuse(&format!(
            "no release set of {sha} from {canary} within {} minutes: {reason}",
            ROLLOUT_TIME.as_secs() / 60
        )))
    }

    /// Keep one finding for as long as this host cannot take a set.
    fn refuse(&self, reason: &str) -> io::Error {
        let reason = redact::redact(reason);
        report_failure(self.home, self.host, STEP, MARKER, self.sha, &reason);
        io::Error::other(reason.to_string())
    }

    /// The command that reads from the canary over the fleet's SSH route.
    fn remote(&self) -> Result<Command, String> {
        let registry =
            HostRegistry::load(&registry_path(self.home)).map_err(|error| error.to_string())?;
        let canary = registry
            .resolve(self.canary)
            .ok_or_else(|| format!("hosts.json has no host {}", self.canary))?;
        if registry
            .resolve(&registry.self_host)
            .is_some_and(|own| own.id == canary.id)
        {
            return Err("this host is the canary, which has to build for itself".into());
        }
        let route = canary
            .ssh_route()
            .ok_or_else(|| format!("hosts.json has no SSH route to {}", canary.id))?;
        let mut command = host_command::ssh(&route).map_err(|error| error.to_string())?;
        // A plain SSH shell may lack the release directory on PATH; a WSL guest gets its own.
        let program = if let Some(distro) = &canary.wsl_distro {
            let path = canary.env.get("PATH").map(String::as_str);
            command.args(host_command::wsl_exec(distro, path).map_err(|error| error.to_string())?);
            "plangraph"
        } else {
            "~/.local/bin/plangraph"
        };
        command.args([program, "host-sync", ARG, self.sha]);
        Ok(command)
    }

    /// Stream the index, or the program `name`, into `destination`.
    fn transfer(&self, name: Option<&str>, destination: &Path) -> Result<(), Failure> {
        let mut command = self.remote().map_err(Failure::Wrong)?;
        command.args(name);
        host_command::output_file(&mut command, TRANSFER_TIME, |mut output| {
            io::copy(&mut output, &mut File::create(destination)?).map(drop)
        })
        .map_err(|error| {
            let what = name.unwrap_or(INDEX);
            Failure::Absent(format!("cannot read {what} from the canary: {error}"))
        })
    }

    /// The programs to take from a set: all of it, so that a hook only a newer release's CLI
    /// can list arrives too, without the Keeper's own on a host that has no Keeper. A set that
    /// lacks a program this release lists is refused.
    fn selection(&self, index: &Index) -> Result<Vec<String>, Failure> {
        let wrong = |error: io::Error| Failure::Wrong(error.to_string());
        let listed: BTreeSet<_> = programs(self.repo, self.sha, self.home, self.keeper)
            .map_err(wrong)?
            .into_iter()
            .map(|(_, name)| executable(&name))
            .collect();
        if let Some(name) = listed
            .iter()
            .find(|name| !index.programs.contains_key(*name))
        {
            return Err(Failure::Wrong(format!("the set lacks {name}")));
        }
        let mut keepers = BTreeSet::new();
        if !self.keeper {
            let always = plan::marked_at(self.repo, self.sha, false).map_err(wrong)?;
            let all = plan::marked_at(self.repo, self.sha, true).map_err(wrong)?;
            keepers.extend(
                all.into_iter()
                    .filter(|program| !always.contains(program))
                    .map(|(_, name)| executable(&name)),
            );
        }
        Ok(index
            .programs
            .keys()
            .filter(|name| listed.contains(*name) || !keepers.contains(*name))
            .cloned()
            .collect())
    }

    /// Check identity before any program is read, then each selected program's digest.
    fn fetch(&self) -> Result<Set, Failure> {
        let wrong = |error: io::Error| Failure::Wrong(error.to_string());
        let state = state_path(self.home);
        fs::create_dir_all(&state).map_err(wrong)?;
        let directory = tempfile::Builder::new()
            .prefix("release-set-")
            .tempdir_in(state)
            .map_err(wrong)?;
        let index_path = directory.path().join(INDEX);
        self.transfer(None, &index_path)?;
        let mut bytes = Vec::new();
        File::open(&index_path)
            .and_then(|mut file| file.read_to_end(&mut bytes))
            .map_err(wrong)?;
        let index: Index = serde_json::from_slice(&bytes)
            .map_err(|error| Failure::Wrong(format!("the set index is not readable: {error}")))?;
        let release = ReleaseStamp::from_revision(self.repo, self.sha).map_err(wrong)?;
        check_identity(&index, &release.head).map_err(Failure::Wrong)?;
        let mut binaries = BTreeMap::new();
        for name in self.selection(&index)? {
            let part = directory.path().join(format!("{name}.part"));
            self.transfer(Some(&name), &part)?;
            let path = directory.path().join(&name);
            let sha256 = publish(&part, &path, Some(&index.programs[&name])).map_err(|error| {
                Failure::Wrong(format!(
                    "{name} does not have the sha256 of the set index: {error}"
                ))
            })?;
            let release_stamp = release.digest.clone();
            binaries.insert(
                name,
                ArtifactRecord {
                    sha256,
                    release_stamp,
                },
            );
        }
        receipt(&release.head, &release.rust_tree, binaries.clone())
            .verify(&release)
            .map_err(wrong)?;
        Ok(Set {
            directory,
            head: release.head,
            rust_tree: release.rust_tree,
            binaries,
        })
    }
}

/// Put `marker` down if it does not stand yet, and return since when it does.
pub(super) fn mark(home: &Path, marker: &str) -> io::Result<SystemTime> {
    let state = state_path(home);
    fs::create_dir_all(&state)?;
    let marker = state.join(marker);
    match File::create_new(&marker) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    fs::metadata(marker)?.modified()
}

/// End the wait for a set and close its finding.
pub(super) fn settle(home: &Path, host: &str, sha: &str) {
    close(home, host, STEP, MARKER, sha);
}

/// Publish the finding even when the rollout state cannot currently hold its marker.
pub(super) fn report_failure(
    home: &Path,
    host: &str,
    step: &str,
    marker: &str,
    sha: &str,
    reason: &str,
) {
    if let Err(error) = mark(home, marker) {
        eprintln!("WARN release set marker: {error}");
    }
    if let Err(error) = oversight::release_set(home, host, step, sha, Some(reason)) {
        error.report();
    }
}

/// Close the finding named by the marker or discover a markerless one without taking the lock.
pub(super) fn close(home: &Path, host: &str, step: &str, marker: &str, sha: &str) {
    let marker = state_path(home).join(marker);
    let marked = marker.is_file();
    if !marked {
        match oversight::release_set_open(home, host, step) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                error.report();
                return;
            }
        }
    }
    if let Err(error) = oversight::release_set(home, host, step, sha, None) {
        error.report();
        return;
    }
    if marked {
        match fs::remove_file(&marker) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                eprintln!("WARN release set marker: {error}");
            }
            _ => {}
        }
    }
}

/// The set a manual release command installs, or `None` on a host that builds for itself.
pub(super) fn for_manual(
    repo: &Path,
    home: &Path,
    xdg_config: Option<&Path>,
    sha: &str,
    keeper: bool,
) -> io::Result<Option<Set>> {
    if !receives(home)? {
        return Ok(None);
    }
    let (host, canary) = rollout::identity(home, xdg_config).map_err(|error| {
        io::Error::other(format!(
            "build = \"receive\" needs a host-sync.json that names the canary: {error}"
        ))
    })?;
    let wanted = Wanted {
        repo,
        home,
        host: &host,
        canary: &canary,
        sha,
        keeper,
    };
    wanted.receive()?.map(Some).ok_or_else(|| {
        io::Error::other(format!(
            "waiting for the release set of {sha} from {canary}; nothing was installed"
        ))
    })
}
