//! Hand the verified candidate CLI the complete activation and readback transaction.
use super::rollout::restore::Snapshot;
use super::{
    binary_dir, build, cargo_path, claude_hooks, executable, git, install_with, plan, units,
    BuildRelease, InstallHost, Readback, ReleaseReceipt, ReleaseStamp,
};
use crate::deploy_manifest::stamp::{sha256_file, ArtifactRecord};
use serde_json::Value;
use std::{collections::BTreeMap, env, fs, io, path::Path};

#[path = "rollout_handoff_protocol.rs"]
mod protocol;
pub(in crate::host_sync) use protocol::run;
use protocol::{invoke, Activation, Operation, Request};

pub(in crate::host_sync) const ARG: &str = "--candidate-release-v1";
const CLI_MANIFEST: &str = "rust/plangraph-cli/Cargo.toml";

/// Retain the rollout lock and recover an interrupted manual transaction before direct install.
pub(super) fn install_current(
    repo: &Path,
    home: &Path,
    xdg_config: Option<&Path>,
    keeper: bool,
    host: &str,
) -> io::Result<()> {
    let state = super::state_path(home);
    fs::create_dir_all(&state)?;
    let _guard = crate::atomic::try_lock(&state.join("host-rollout"))?;
    let pending = state.join("rollout-restore.json");
    super::refresh_main::recover_manual(repo, home, xdg_config, &pending)?;
    let head = git(repo, &["rev-parse", "HEAD"])?;
    manual_activate(repo, home, &head, &head, keeper, host, &pending, || Ok(()))?
        .ok_or_else(|| io::Error::other("candidate CLI disappeared from release"))?;
    Ok(())
}

/// Stage a manually admitted release before taking a restore snapshot or parsing its manifest.
#[allow(clippy::too_many_arguments)]
pub(super) fn manual_activate(
    repo: &Path,
    home: &Path,
    base: &str,
    head: &str,
    keeper: bool,
    host: &str,
    pending: &Path,
    verify_current: impl FnOnce() -> io::Result<()>,
) -> io::Result<Option<String>> {
    let Some(candidate) = Candidate::stage(repo, home, head, keeper, &[], None)? else {
        return Ok(None);
    };
    let mut snapshot = Snapshot::start_release(pending, repo, home, keeper, base, head, None)
        .map_err(io::Error::other)?;
    let result = candidate
        .activate(repo, home, keeper, &[], pending, base, host, None, true)
        .and_then(|activation| {
            verify_current()?;
            activation.receipt["rust_tree"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| io::Error::other("candidate readback is missing its Rust tree"))
        });
    let result = snapshot.after_candidate(result);
    match result {
        Ok(tree) => {
            snapshot.finish().map_err(io::Error::other)?;
            Ok(Some(tree))
        }
        Err(error) => {
            snapshot
                .restore_release(repo, home)
                .and_then(|()| snapshot.finish())
                .map_err(|restore| {
                    io::Error::other(format!("{error}; release rollback: {restore}"))
                })?;
            Err(error)
        }
    }
}

/// Check whether the pinned revision contains the release CLI before consulting its manifest schema.
pub(super) fn has_candidate(repo: &Path, head: &str) -> io::Result<bool> {
    git(repo, &["ls-tree", "--name-only", head, "--", CLI_MANIFEST])
        .map(|paths| paths == CLI_MANIFEST)
}

/// Install hooks, advance the checkout, and publish the exact release under one restore journal.
#[allow(clippy::too_many_arguments)]
pub(super) fn publish_release<T>(
    repo: &Path,
    head: &str,
    host: &InstallHost<'_>,
    keeper: bool,
    source: Option<&BuildRelease<'_>>,
    explicit: &[String],
    snapshot: &mut Snapshot,
    mut stage: impl FnMut(&'static str),
    before_install: impl FnOnce() -> io::Result<T>,
) -> io::Result<(Vec<String>, T)> {
    if !super::release_inputs_clean(repo)? {
        return Err(io::Error::other("activation requires clean release inputs"));
    }
    stage("install-hooks");
    claude_hooks::install(repo, head, host.home, source, |paths| {
        snapshot.capture_paths(paths).map_err(io::Error::other)
    })?;
    stage("advance");
    git(repo, &["merge", "--ff-only", head])?;
    if git(repo, &["rev-parse", "HEAD"])? != head {
        return Err(io::Error::other("checkout HEAD differs from the candidate"));
    }
    stage("install");
    install_with(
        repo,
        host,
        keeper,
        plan::plan,
        source,
        units::Changes {
            explicit,
            snapshot: Some(snapshot),
        },
        before_install,
    )
}

/// Hold the verified artifacts independently of the Cargo target and producer lock.
pub(super) struct Candidate {
    directory: tempfile::TempDir,
    release: ReleaseStamp,
    executable_digest: String,
}

impl Candidate {
    /// Build or copy the exact candidate, then ask its CLI to validate all planning inputs.
    pub(super) fn stage(
        repo: &Path,
        home: &Path,
        head: &str,
        keeper: bool,
        explicit: &[String],
        producer: Option<&BuildRelease<'_>>,
    ) -> io::Result<Option<Self>> {
        if !has_candidate(repo, head)? {
            return Ok(None);
        }
        let state = super::state_path(home);
        fs::create_dir_all(&state)?;
        let directory = tempfile::Builder::new()
            .prefix("candidate-release-")
            .tempdir_in(state)?;
        let release = ReleaseStamp::from_revision(repo, head)?;
        let destination = directory.path();
        // A newer candidate may register hooks this CLI cannot read; the candidate's plan judges.
        let hooks = claude_hooks::required(repo, head, home).unwrap_or_else(|error| {
            eprintln!("WARN cannot read the candidate's Claude hooks: {error}");
            BTreeMap::new()
        });
        claude_hooks::refuse_shared_names(repo, head, keeper, &hooks)?;
        let receipt = if let Some(producer) = producer {
            producer.receipt.verify(&release)?;
            if producer.receipt.activated_head() != head {
                return Err(io::Error::other(
                    "artifact producer is not on the candidate",
                ));
            }
            let mut receipt = stage_files(
                producer.bin,
                destination,
                &release,
                producer.receipt.binaries.keys().cloned(),
                Some(&producer.receipt),
            )?;
            let absent = claude_hooks::distinct(
                hooks
                    .into_values()
                    .filter(|hook| !claude_hooks::records(&receipt, hook)),
            )?;
            if !absent.is_empty() {
                let built = stage_build(repo, home, destination, &release, |_, _| Ok(absent))?;
                receipt.binaries.extend(built.binaries);
            }
            receipt
        } else {
            stage_build(repo, home, destination, &release, |source, cargo| {
                let metadata = plan::workspace_metadata(source, cargo)?;
                let (marked, _) =
                    super::prepare(&metadata, keeper, plan::plan).map_err(io::Error::other)?;
                let binaries =
                    claude_hooks::distinct(marked.into_iter().chain(hooks.into_values()))?;
                let names: Vec<_> = binaries.iter().map(|(_, name)| name.clone()).collect();
                plan::check_installed(&metadata, &names, keeper).map_err(io::Error::other)?;
                Ok(binaries)
            })?
        };
        let cli = executable("plangraph");
        let executable_digest = receipt
            .binaries
            .get(&cli)
            .ok_or_else(|| io::Error::other("candidate receipt is missing plangraph"))?
            .sha256
            .clone();
        receipt.save(&destination.join("release"))?;
        let candidate = Self {
            directory,
            release,
            executable_digest,
        };
        candidate.request(
            repo,
            home,
            keeper,
            Operation::Plan {
                staged: candidate.directory.path().into(),
                units: explicit.to_vec(),
            },
        )?;
        Ok(Some(candidate))
    }

    /// Run the complete activation with the staged CLI, loading the existing restore journal.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn activate(
        &self,
        repo: &Path,
        home: &Path,
        keeper: bool,
        units: &[String],
        snapshot: &Path,
        base: &str,
        host: &str,
        carryover: Option<BTreeMap<String, String>>,
        profile: bool,
    ) -> io::Result<Activation> {
        let value = self.request(
            repo,
            home,
            keeper,
            Operation::Activate {
                staged: self.directory.path().into(),
                units: units.to_vec(),
                snapshot: snapshot.into(),
                base: base.into(),
                host: host.into(),
                carryover,
                profile,
                parent_health: true,
            },
        )?;
        Ok(serde_json::from_value(value)?)
    }

    /// Resolve unit ownership using the failed candidate even after the host has restored.
    pub(super) fn owner(
        &self,
        repo: &Path,
        home: &Path,
        keeper: bool,
        marker: &str,
    ) -> io::Result<String> {
        let output = self.request(
            repo,
            home,
            keeper,
            Operation::Owner {
                marker: marker.into(),
            },
        )?;
        output
            .as_str()
            .filter(|owner| super::object_id(owner))
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("candidate did not return an owning revision"))
    }

    /// Bind an operation to the private executable and its exact release.
    fn request(
        &self,
        repo: &Path,
        home: &Path,
        keeper: bool,
        operation: Operation,
    ) -> io::Result<Value> {
        invoke(
            &self.directory.path().join(executable("plangraph")),
            Request::new(
                repo,
                home,
                &self.release,
                keeper,
                &self.executable_digest,
                operation,
            )?,
        )
    }
}

/// Compile the selected programs of the pinned candidate into the private staging directory.
fn stage_build(
    repo: &Path,
    home: &Path,
    destination: &Path,
    release: &ReleaseStamp,
    select: impl FnOnce(&Path, &Path) -> io::Result<Vec<plan::Binary>>,
) -> io::Result<ReleaseReceipt> {
    build::with_source_at(repo, &release.head, |source| {
        let cargo = cargo_path(home, env::var_os("PATH").as_deref());
        let binaries = select(source, &cargo)?;
        let arguments = plan::build_args(&binaries);
        build::with_artifacts(repo, source, &cargo, &arguments, |artifacts| {
            build::verify_artifacts(artifacts, &binaries)?;
            stage_files(
                artifacts,
                destination,
                release,
                binaries.iter().map(|(_, name)| executable(name)),
                None,
            )
        })
    })
}

/// Build the unchanged artifact receipt format while replacing targets privately.
fn stage_files(
    source: &Path,
    destination: &Path,
    release: &ReleaseStamp,
    names: impl IntoIterator<Item = String>,
    producer: Option<&ReleaseReceipt>,
) -> io::Result<ReleaseReceipt> {
    let mut binaries = BTreeMap::new();
    for name in names {
        let expected = producer.map(|receipt| receipt.binaries[&name].sha256.as_str());
        let sha256 = build::publish(&source.join(&name), &destination.join(&name), expected)?;
        binaries.insert(
            name,
            ArtifactRecord {
                sha256,
                release_stamp: release.digest.clone(),
            },
        );
    }
    let receipt = ReleaseReceipt {
        schema: 2,
        build_head: producer.map_or_else(
            || release.head.clone(),
            |receipt| receipt.build_head.clone(),
        ),
        activated_head: Some(release.head.clone()),
        rust_tree: release.rust_tree.clone(),
        binaries,
        units: Default::default(),
    };
    receipt.verify(release)?;
    Ok(receipt)
}

/// Prefer the verified installed candidate when the release differs from this executable.
pub(super) fn verify(
    repo: &Path,
    home: &Path,
    release: &ReleaseStamp,
    keeper: bool,
    scope: Readback,
    receipt: &ReleaseReceipt,
) -> io::Result<Option<Value>> {
    if !has_candidate(repo, &release.head)? {
        return Ok(None);
    }
    let name = executable("plangraph");
    let installed = binary_dir(home).join(&name);
    let artifact = receipt
        .binaries
        .get(&name)
        .ok_or_else(|| io::Error::other("release receipt is missing the candidate verifier"))?;
    if sha256_file(&env::current_exe()?).map_err(io::Error::other)? == artifact.sha256 {
        return Ok(None);
    }
    let result = invoke(
        &installed,
        Request::new(
            repo,
            home,
            release,
            keeper,
            &artifact.sha256,
            Operation::Verify(scope),
        )?,
    )?;
    if result["head"] != release.head || result["schema"] != 1 || result["status"] != "current" {
        return Err(io::Error::other(
            "candidate readback did not attest the requested release",
        ));
    }
    Ok(Some(result))
}
