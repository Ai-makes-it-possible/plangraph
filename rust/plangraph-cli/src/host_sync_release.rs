//! Build and publish the host tooling from the synchronized Rust tree.
use super::{is_executable, plan, Env};
use crate::deploy_manifest::stamp::{
    object_id, sha256_file, ReleaseReceipt, ReleaseStamp, EXCEPTIONS_PATH,
};
use crate::deploy_manifest::MANIFEST_PATH;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::{env, fs};

const ARTIFACT_RECEIPT_ENV: &str = "PLANGRAPH_RELEASE_ARTIFACT_RECEIPT";

#[path = "host_sync_release/build.rs"]
mod build;
#[path = "host_sync_release/claude_hooks.rs"]
mod claude_hooks;
#[path = "host_sync_release/controller.rs"]
mod controller;
#[path = "host_sync_release/fleet.rs"]
pub(crate) mod fleet;
#[cfg(target_os = "linux")]
#[path = "host_sync_release/live_services.rs"]
mod live_services;
#[cfg(target_os = "linux")]
#[path = "host_sync_release/process_reader.rs"]
mod process_reader;
#[path = "host_sync_release/projections.rs"]
mod projections;
#[path = "host_sync_release/publication.rs"]
mod publication;
use publication::{activate_locked, publish_release, InstallHost};
#[path = "host_sync_release/readback.rs"]
mod readback;
#[path = "host_sync_release/receipt_health.rs"]
pub(crate) mod receipt_health;
use build::publish;
pub(super) use readback::check;
use readback::{readback, Readback};
#[path = "host_sync_release/rollout_artifacts.rs"]
mod rollout_artifacts;
#[path = "host_sync_release/rollout_handoff.rs"]
pub(super) mod rollout_handoff;
#[path = "host_sync_release/unit_files.rs"]
mod unit_files;
#[path = "host_sync_release/unit_plan.rs"]
mod unit_plan;
#[path = "host_sync_release/unit_preconditions.rs"]
mod unit_preconditions;
pub(crate) use unit_preconditions::entry_exists as hold_entry_exists;
pub(crate) use unit_preconditions::hold_state as hold_record;
#[path = "host_sync_release/units.rs"]
mod units;
use rollout_artifacts::BuildRelease;
#[path = "host_sync_release/refresh_main.rs"]
pub(super) mod refresh_main;
#[path = "host_sync_release/restart_plan.rs"]
mod restart_plan;
#[path = "host_sync_release/rollout.rs"]
pub(super) mod rollout;
pub(super) use restart_plan::{apply_run as apply_restart, run as plan_restart};

pub(crate) use super::plan::cargo_path;
pub(super) use crate::deploy_manifest::stamp::git;

pub(crate) fn stamp_path(state: &Path, keeper: bool) -> PathBuf {
    state.join(if keeper {
        "release-keeper-built-tree"
    } else {
        "release-built-tree"
    })
}

pub(crate) fn state_path(home: &Path) -> PathBuf {
    pg_worker_core::admission::release::state_path(home)
}

type Planner = fn(&serde_json::Value, bool) -> Result<Vec<plan::Binary>, String>;

/// The binaries to install and the cargo arguments that build them, checked against the workspace
/// marks. `planner` is the generator under check; the check does not trust it.
fn prepare(
    metadata: &serde_json::Value,
    keeper: bool,
    planner: Planner,
) -> Result<(Vec<plan::Binary>, Vec<String>), String> {
    let binaries = planner(metadata, keeper)?;
    let args = plan::build_args(&binaries);
    plan::check_build(metadata, &args, keeper)?;
    Ok((binaries, args))
}

pub(crate) fn artifacts_dir(repo: &Path) -> io::Result<PathBuf> {
    Ok(explicit_target(repo)?.join("release"))
}

fn explicit_target(repo: &Path) -> io::Result<PathBuf> {
    let target = env::var_os("CARGO_TARGET_DIR")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| io::Error::other("CARGO_TARGET_DIR must name the shared target"))?;
    Ok(repo.join("rust").join(target))
}

pub(crate) fn binary_dir(home: &Path) -> PathBuf {
    home.join(".local/bin")
}

/// Whether the release of the host under `home` holds `pg-keeper-backup`. The `keeper` role
/// decides, as `deploy/manifest.toml` places that binary there; a `requested` release adds it to
/// another host. A keeper host refuses `false`: its installed unit would run an old program.
fn keeper_backup(home: &Path, requested: Option<bool>) -> Result<bool, String> {
    let config = crate::deploy_manifest::report::config(home);
    // The unit plan refuses unreadable roles before any install. Here they must not stop a
    // readback or the recovery of an interrupted rollout.
    let keeper = match crate::deploy_manifest::this_host_roles(&config) {
        Ok(roles) => roles.contains("keeper"),
        Err(error) => {
            eprintln!("WARN release roles: {error}");
            false
        }
    };
    if keeper && requested == Some(false) {
        return Err("keeper_backup_required: this host holds the keeper role; \
                    remove with_keeper_backup=false from host-sync.json"
            .into());
    }
    Ok(keeper || requested == Some(true))
}

/// Stage the candidate for direct installation and preserve binary-only release support.
fn install(repo: &Path, home: &Path, keeper: bool) -> io::Result<()> {
    let env = Env::from_process();
    let repo = repo.canonicalize()?;
    let head = git(&repo, &["rev-parse", "HEAD"])?;
    let host = InstallHost::local(home, env.host_name.as_deref().unwrap_or("local"));
    if rollout_handoff::has_candidate(&repo, &head)? {
        return rollout_handoff::install_current(
            &repo,
            home,
            env.xdg_config_home.as_deref(),
            keeper,
            host.name,
        );
    }
    let state = state_path(home);
    fs::create_dir_all(&state)?;
    let _rollout = crate::atomic::try_lock(&state.join("host-rollout"))?;
    install_with(
        &repo,
        &host,
        keeper,
        plan::plan,
        None,
        units::Changes::default(),
        || claude_hooks::install(&repo, &head, home, None, |_| Ok(())),
    )?;
    super::host_profile::observe_local_release(&repo, home, |_| Ok(()))
}

fn release_inputs_clean(repo: &Path) -> io::Result<bool> {
    git(
        repo,
        &[
            "status",
            "--porcelain",
            "--",
            "rust",
            MANIFEST_PATH,
            EXCEPTIONS_PATH,
        ],
    )
    .map(|status| status.is_empty())
}

/// Install a planned release and return the binary names and pre-publication observation.
fn install_with<T>(
    repo: &Path,
    host: &InstallHost<'_>,
    keeper: bool,
    planner: Planner,
    source: Option<&BuildRelease<'_>>,
    mut changes: units::Changes<'_>,
    before_install: impl FnOnce() -> io::Result<T>,
) -> io::Result<(Vec<String>, T)> {
    let repo = repo.canonicalize()?;
    let home = host.home;
    let bin = binary_dir(home);
    let state = state_path(home);
    fs::create_dir_all(&state)?;
    let _lock = pg_worker_core::lockfile::try_lock(&state.join("release-install.lock"))
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("another host release install is running"))?;
    let stamp = stamp_path(&state, keeper);
    let release = ReleaseStamp::from_repo(&repo)?;
    let explicit = changes.explicit;
    let direct = changes.snapshot.is_none();
    let plan_units = || unit_plan::prepare(&repo, &release, home, explicit, host.systemd());
    let unit_plan = plan_units()?;
    let tree = &release.rust_tree;
    if let Some(source) = source {
        source.receipt.verify(&release)?;
        if source.receipt.activated_head() != release.head || !release_inputs_clean(&repo)? {
            return Err(io::Error::other(
                "checkout differs from the build host release",
            ));
        }
        let names: Vec<_> = source.receipt.binaries.keys().cloned().collect();
        changes.capture_binaries(&bin, &names)?;
        return activate_locked(&state, direct, || {
            let observation = before_install()?;
            publish_release(
                &repo,
                host,
                &stamp,
                &release,
                source.bin,
                &names,
                (Some(&source.receipt), changes.snapshot, unit_plan),
            )?;
            Ok((names, observation))
        });
    }
    let cargo = cargo_path(home, env::var_os("PATH").as_deref());
    let metadata = plan::workspace_metadata(&repo, &cargo)?;
    let (binaries, build_args) = prepare(&metadata, keeper, planner).map_err(io::Error::other)?;
    let names: Vec<_> = binaries.iter().map(|(_, name)| executable(name)).collect();
    let reusable = fs::read_to_string(&stamp)
        .ok()
        .filter(|saved| saved.trim() == tree)
        .and_then(|_| ReleaseReceipt::load(&stamp, &release).ok())
        .filter(|receipt| {
            receipt.binaries.len() == binaries.len()
                && binaries
                    .iter()
                    .all(|(_, name)| receipt.binaries.contains_key(&executable(name)))
                && verify_installed(&bin, receipt).is_ok()
        });
    if let Some(mut receipt) = reusable {
        if ReleaseStamp::from_repo(&repo)? != release {
            return Err(io::Error::other(
                "checkout changed during release verification",
            ));
        }
        changes.capture_binaries(&bin, &names)?;
        return activate_locked(&state, direct, || {
            let observation = before_install()?;
            projections::refresh(home)?;
            receipt.units = units::install(unit_plan, host, changes.snapshot)?;
            if ReleaseStamp::from_repo(&repo)? != release {
                return Err(io::Error::other(
                    "checkout changed during release activation",
                ));
            }
            receipt.activated_head = Some(release.head.clone());
            receipt.save(&stamp)?;
            println!("SAME release {tree}");
            Ok((names, observation))
        });
    }
    if !release_inputs_clean(&repo)? {
        return Err(io::Error::other(
            "checkout has local changes to release inputs",
        ));
    }
    build::with_artifacts(&repo, &repo, &cargo, &build_args, |artifacts| {
        if ReleaseStamp::from_repo(&repo)? != release || !release_inputs_clean(&repo)? {
            return Err(io::Error::other(
                "checkout release inputs changed during release build",
            ));
        }
        build::verify_artifacts(artifacts, &binaries)?;
        let installed: Vec<_> = binaries.iter().map(|(_, name)| name.clone()).collect();
        plan::check_installed(&metadata, &installed, keeper).map_err(io::Error::other)?;
        changes.capture_binaries(&bin, &names)?;
        let unit_plan = plan_units()?;
        activate_locked(&state, direct, || {
            let observation = before_install()?;
            publish_release(
                &repo,
                host,
                &stamp,
                &release,
                artifacts,
                &names,
                (None, changes.snapshot, unit_plan),
            )?;
            Ok((names, observation))
        })
    })
}

pub(crate) fn executable(name: &str) -> String {
    format!("{name}{}", env::consts::EXE_SUFFIX)
}

/// Install a release for the current host and report its outcome to the CLI.
pub(super) fn run(args: &[OsString]) -> i32 {
    let (repo, keeper) = match args {
        [repo] => (repo, false),
        [repo, flag] if flag == "--with-keeper-backup" => (repo, true),
        _ => {
            eprintln!("usage: host-sync --install-release REPO [--with-keeper-backup]");
            return 2;
        }
    };
    let home = Env::from_process().home;
    let result = home
        .as_deref()
        .ok_or_else(|| io::Error::other("HOME is not set"))
        .and_then(|home| {
            let keeper = keeper_backup(home, keeper.then_some(true)).map_err(io::Error::other)?;
            install(Path::new(repo), home, keeper)
        });
    match result {
        Ok(()) => {
            // Informational: unmanaged site executables show up in every host-sync log; the
            // failing gate is `plangraph doctor site`.
            if let Some(home) = home {
                println!(
                    "{}",
                    super::muse_check(env::var_os("PATH").as_deref(), Some(&home))
                );
                // The host's Rust build settings, and the name of an OpenCode the spawner cannot
                // find, come with every release: a fresh host has them after its first sync, an
                // existing host keeps the keys it set itself.
                for component in ["rust-build", "opencode-path"] {
                    let (code, rows) = crate::setup::run_selected(
                        &home,
                        crate::setup::MANIFEST,
                        crate::setup::Mode::Apply,
                        Some(component),
                    );
                    for row in rows {
                        println!("{component} setup: {row}");
                    }
                    if code != 0 {
                        eprintln!("WARN {component} setup failed (exit {code})");
                    }
                }
                println!("{}", crate::site::check::host_sync_line(&home));
                if let Some(line) = crate::fleet_client::status(&home) {
                    println!("{line}");
                }
            }
            0
        }
        Err(error) => {
            eprintln!("FAIL release install: {error}");
            1
        }
    }
}

pub(crate) fn verify_installed(bin: &Path, receipt: &ReleaseReceipt) -> io::Result<()> {
    for (name, artifact) in &receipt.binaries {
        let path = bin.join(name);
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
            || !is_executable(&path)
            || sha256_file(&path).map_err(io::Error::other)? != artifact.sha256
        {
            return Err(io::Error::other(format!(
                "installed binary differs: {name}"
            )));
        }
    }
    Ok(())
}

/// Keep artifact identity evidence distinct from a live protocol check.
fn reader_readback(
    check_reader: bool,
    check: impl FnOnce(bool) -> io::Result<Option<bool>>,
) -> io::Result<(Option<bool>, Option<bool>)> {
    if check_reader {
        check(true).map(|current| (current, None))
    } else {
        Ok((None, check(false).ok().flatten()))
    }
}

#[cfg(test)]
#[path = "host_sync_release/tests.rs"]
mod tests;
