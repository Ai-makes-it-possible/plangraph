//! Keep the same exclusive Cargo target across invocations from one writer checkout.
use super::*;
use crate::{
    cargo_build_target::{self, Placement},
    cargo_cache::{self, BuildMount},
};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

const CHECKOUT: &str = ".pg-writer-checkout";
const OWNER: &str = ".pg-writer-owner";

pub struct WriterSlot {
    pub pin: Placement,
    lease: SlotLease,
    _mount: Option<BuildMount>,
}

impl WriterSlot {
    /// Admit the checkout on its saved mount and acquire the target for the whole launch.
    pub fn acquire(cwd: &Path, state: &Path, requested: Option<&OsStr>) -> io::Result<Self> {
        let cwd = cwd.canonicalize()?;
        let checkout = cwd
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .unwrap_or(&cwd);
        let (device, inode) = crate::disk_hygiene::file_identity(&checkout.metadata()?);
        let mut identity = Sha256::new();
        identity.update(device.to_le_bytes());
        identity.update(inode.to_le_bytes());
        identity.update(checkout.as_os_str().as_bytes());
        let id = format!("run-hand-{:x}", identity.finalize());
        let bindings = state.join("writer-cargo-bindings");
        crate::run::record_io::ensure_private_dir(&bindings)?;
        let binding = bindings.join(&id);
        let _binding = try_exclusive_lease(&binding)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::WouldBlock, "writer Cargo binding is in use")
        })?;
        let saved = match fs::read(&binding) {
            Ok(bytes) => {
                Some(serde_json::from_slice::<Placement>(&bytes).map_err(io::Error::other)?)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let pin = match saved {
            Some(saved) => cargo_build_target::resolve(Some(&saved))?,
            None => cargo_build_target::resolve_child()?,
        };
        if requested.is_some() {
            cargo_cache::require_writer_target(checkout, requested, &pin.primary)?;
        }
        let target = run_target_path(&pin.primary, &id)?;
        let pool = target.parent().expect("run target has a parent");
        for path in [&pin.primary, pool, &target] {
            cargo_cache::require_writer_target(checkout, Some(path.as_os_str()), path)?;
            if path.is_symlink() {
                return Err(io::Error::other("writer Cargo path is a symlink"));
            }
        }
        let mount = BuildMount::open(&pin)?;
        if let Some(mount) = &mount {
            mount.directory(pool)?;
        } else {
            fs::create_dir_all(pool)?;
        }
        let (_admission, headroom) =
            cargo_pool::admit_writer(&pin, state, cargo_pool::configured_cap_bytes())?;
        let budget = crate::disk_runtime::disk_space(pool)?
            .free
            .saturating_sub(crate::work_disks::MIN_FREE_BYTES)
            .min(headroom);
        pin.revalidate()?;
        let lease = acquire_at(&pin.primary, pool, &target, &id, budget)?;
        if let Some(owner) = bound_owner(&target)? {
            let policy = crate::cleanup_policy::Policy::load()?;
            if crate::sweep_runs::target_run_ownership(state, &owner, None, &policy)?.active {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "writer Cargo target has a live session",
                ));
            }
        }
        crate::run::record_io::atomic_write_private(
            &target.join(CHECKOUT),
            checkout.as_os_str().as_bytes(),
        )?;
        crate::run::record_io::atomic_write_private(
            &binding,
            &serde_json::to_vec(&pin).map_err(io::Error::other)?,
        )?;
        Ok(Self {
            pin,
            lease,
            _mount: mount,
        })
    }

    /// Keep the primary placement available to child tools while both Cargo paths use the lease.
    pub fn configure(&self, command: &mut Command) -> io::Result<()> {
        self.pin.revalidate()?;
        command.envs(cargo_build_target::pinned_environment(&self.pin)?);
        cargo_pool::configure_writer_slot(command, &self.lease.path);
        cargo_pool::configure_build_command_at(
            command,
            &self.pin.primary,
            cargo_pool::host_cores(),
            None,
            crate::rust_build::BuildMode::Writer,
            crate::priority::Class::AGENT,
        )
    }

    /// Transfer the open lease to the supervisor of a detached session.
    pub fn hand_off(&mut self, command: &mut Command, run: &str) -> io::Result<()> {
        self.track_owner(run)?;
        command
            .arg(&self.lease.path)
            .stdin(std::process::Stdio::from(self.lease.lock_file()?));
        command.spawn()?;
        self.lease.hand_off();
        Ok(())
    }

    /// Keep recovery aware of the child even if its foreground launcher crashes.
    pub fn track_owner(&self, run: &str) -> io::Result<()> {
        crate::run::record_io::atomic_write_private(&self.lease.path.join(OWNER), run.as_bytes())
    }

    /// Keep the inherited lock open until the detached writer's lifecycle releases ownership.
    pub fn hold(state: &Path, run: &str, target: &Path) -> io::Result<()> {
        use crate::disk_hygiene::file_identity;
        let lock = cargo_cache::lease_lock_path(target)?;
        if bound_owner(target)?.as_deref() != Some(run)
            || file_identity(&fs::metadata("/proc/self/fd/0")?) != file_identity(&lock.metadata()?)
        {
            return Err(io::Error::other(
                "session supervisor has no inherited Cargo lease",
            ));
        }
        // SAFETY: descriptor 0 was verified as the writer's lock file above.
        if unsafe { libc::flock(0, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let record = crate::run::record::run_dir(state, run)
            .map_err(io::Error::other)?
            .join("record.json");
        loop {
            match fs::read(&record) {
                Ok(bytes)
                    if serde_json::from_slice(&bytes)
                        .ok()
                        .is_some_and(|row| crate::sweep_runs::finished(&row).unwrap_or(false)) =>
                {
                    break
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                _ => std::thread::sleep(Duration::from_secs(1)),
            }
        }
        touch_run_target(target);
        fs::remove_file(cargo_pool::lease_file_path(target)?)
    }
}

impl Drop for WriterSlot {
    fn drop(&mut self) {
        touch_run_target(&self.lease.path);
    }
}

pub(super) fn bound_checkout(dir: &Path) -> io::Result<Option<PathBuf>> {
    use std::os::unix::ffi::OsStringExt;
    match fs::read(dir.join(CHECKOUT)) {
        Ok(bytes) => Ok(Some(PathBuf::from(OsString::from_vec(bytes)))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn bound_owner(dir: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(dir.join(OWNER)) {
        Ok(id) if crate::run::record::valid_run_id(&id) => Ok(Some(id)),
        Ok(_) => Err(io::Error::other("invalid writer Cargo owner")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
