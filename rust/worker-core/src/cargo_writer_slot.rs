//! Keep an exclusive Cargo target across invocations from one writer checkout.
use super::*;
use crate::{
    cargo_build_target::{self, Placement},
    cargo_cache::{self, BuildMount},
};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
};

const CHECKOUT: &str = ".pg-writer-checkout";
const OWNER: &str = ".pg-writer-owner";

pub struct WriterSlot {
    pub pin: Placement,
    checkout: PathBuf,
    lease: SlotLease,
    _mount: Option<BuildMount>,
    /// The binding of an overlapping successor, saved once ready proves the session.
    unproven: Option<(PathBuf, Vec<u8>)>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct Binding {
    #[serde(flatten)]
    pin: Placement,
    #[serde(default)]
    alternate: bool,
}

struct Checkout {
    path: PathBuf,
    id: String,
    binding: PathBuf,
}

impl Checkout {
    fn new(cwd: &Path, state: &Path) -> io::Result<Self> {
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
        let binding = state.join("writer-cargo-bindings").join(&id);
        Ok(Self {
            path: checkout.to_owned(),
            id,
            binding,
        })
    }

    fn placement(
        &self,
        requested: Option<&OsStr>,
        session: bool,
        predecessor: Option<&str>,
    ) -> io::Result<Binding> {
        let binding: Binding = match fs::read(&self.binding) {
            Ok(bytes) => {
                let mut saved: Binding =
                    serde_json::from_slice(&bytes).map_err(io::Error::other)?;
                // The host's current placement wins: a retired path is not kept alive by a binding.
                let current = cargo_build_target::resolve_child()?;
                if saved.pin.primary == current.primary {
                    saved.pin = cargo_build_target::resolve(Some(&saved.pin))?;
                    saved
                } else {
                    Binding {
                        pin: current,
                        alternate: false,
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Binding {
                pin: cargo_build_target::resolve_child()?,
                alternate: false,
            },
            Err(error) => return Err(error),
        };
        let primary = &binding.pin.primary;
        if primary.is_symlink() {
            if binding.pin.mount.is_some() {
                return Err(io::Error::other("writer Cargo path is a symlink"));
            }
            cargo_build_target::native_directory(primary)?;
        }
        let own = [
            binding.pin.primary.clone(),
            self.target_path(&binding.pin, false)?,
            self.target_path(&binding.pin, true)?,
        ];
        let requested = ambient_kept(requested, session && binding.pin.mount.is_some(), &own)
            .or_else(|| session.then_some(binding.pin.primary.as_os_str()));
        let inherited = if let (Some(predecessor), Some(requested)) = (predecessor, requested) {
            let path = Path::new(requested);
            (same_path(path, &self.target_path(&binding.pin, false)?)
                || same_path(path, &self.target_path(&binding.pin, true)?))
                && !path.is_symlink()
                && bound_owner(path)?.as_deref() == Some(predecessor)
        } else {
            false
        };
        if !inherited {
            cargo_cache::require_writer_target(&self.path, requested, &binding.pin.primary)?;
        }
        Ok(binding)
    }

    fn target(&self, binding: &Binding) -> io::Result<PathBuf> {
        let target = self.target_path(&binding.pin, binding.alternate)?;
        let pool = target.parent().expect("run target has a parent");
        for path in [pool, &target] {
            cargo_cache::require_writer_target(&self.path, Some(path.as_os_str()), path)?;
            if path.is_symlink() {
                return Err(io::Error::other("writer Cargo path is a symlink"));
            }
        }
        Ok(target)
    }

    fn target_path(&self, pin: &Placement, alternate: bool) -> io::Result<PathBuf> {
        let id = if alternate {
            format!("{}-next", self.id)
        } else {
            self.id.clone()
        };
        run_target_path(&pin.primary, &id)
    }
}

impl WriterSlot {
    /// Check hand-writer placement before submitting a transient unit.
    pub fn validate(cwd: &Path, state: &Path, requested: Option<&OsStr>) -> io::Result<Placement> {
        let checkout = Checkout::new(cwd, state)?;
        let binding = checkout.placement(requested, false, None)?;
        checkout.target(&binding)?;
        Ok(binding.pin)
    }

    /// Admit the checkout on its saved mount and take the slot for a foreground or unit writer.
    pub fn acquire(cwd: &Path, state: &Path, requested: Option<&OsStr>) -> io::Result<Self> {
        Self::acquire_for(cwd, state, requested, false, None)
    }

    /// A managed restart can overlap its recorded predecessor on a separate exclusive slot.
    pub fn acquire_session(
        cwd: &Path,
        state: &Path,
        requested: Option<&OsStr>,
        predecessor: Option<&str>,
    ) -> io::Result<Self> {
        Self::acquire_for(cwd, state, requested, true, predecessor)
    }

    fn acquire_for(
        cwd: &Path,
        state: &Path,
        requested: Option<&OsStr>,
        session: bool,
        predecessor: Option<&str>,
    ) -> io::Result<Self> {
        let checkout = Checkout::new(cwd, state)?;
        let parent = checkout.binding.parent().expect("binding directory");
        crate::run::record_io::ensure_private_dir(parent)?;
        let _binding = try_exclusive_lease(&checkout.binding)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::WouldBlock, "writer Cargo binding is in use")
        })?;
        let mut binding = checkout.placement(requested, session, predecessor)?;
        let target = checkout.target(&binding)?;
        let pool = target.parent().expect("run target has a parent");
        let mount = BuildMount::open(&binding.pin)?;
        if let Some(mount) = &mount {
            mount.directory(pool)?;
        } else {
            fs::create_dir_all(pool)?;
        }
        let budget = crate::disk_runtime::disk_space(pool)?
            .free
            .saturating_sub(crate::work_disks::MIN_FREE_BYTES);
        binding.pin.revalidate()?;
        let acquire = |target: &Path| {
            let id = target
                .file_name()
                .and_then(OsStr::to_str)
                .expect("writer target name");
            let lease = acquire_at(&binding.pin.primary, pool, target, id, budget)?;
            let Some(owner) = bound_owner(target)? else {
                return Ok(lease);
            };
            if !owner_finished(&owner_record(state, &owner)?)? {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "writer Cargo target has a live session",
                ));
            }
            Ok(lease)
        };
        let mut overlapped = false;
        let lease = match acquire(&target) {
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    && predecessor.is_some()
                    && bound_owner(&target)?.as_deref() == predecessor =>
            {
                // Ready must prove the successor before stopping the old session.
                overlapped = true;
                binding.alternate = !binding.alternate;
                acquire(&checkout.target(&binding)?)?
            }
            result => result?,
        };
        crate::run::record_io::atomic_write_private(
            &lease.path.join(CHECKOUT),
            checkout.path.as_os_str().as_bytes(),
        )?;
        // An overlapping successor is not proven yet: the saved binding keeps the slot of the
        // predecessor, so a retry of the same ready step finds the same placement. `bind` saves
        // it once ready has proven the successor.
        let saved = serde_json::to_vec(&binding).map_err(io::Error::other)?;
        let unproven = if overlapped {
            Some((checkout.binding.clone(), saved))
        } else {
            crate::run::record_io::atomic_write_private(&checkout.binding, &saved)?;
            None
        };
        Ok(Self {
            pin: binding.pin,
            checkout: checkout.path,
            lease,
            _mount: mount,
            unproven,
        })
    }

    /// The binding a ready launch saves only once the restart controller confirmed the session.
    pub fn pending_binding(&self) -> Option<(&Path, &[u8])> {
        self.unproven
            .as_ref()
            .map(|(path, saved)| (path.as_path(), saved.as_slice()))
    }

    /// Save a pending binding at promotion.
    pub fn apply_binding(path: &Path, saved: &[u8]) -> io::Result<()> {
        crate::run::record_io::atomic_write_private(path, saved)
    }

    /// Make this slot the checkout's saved placement after ready proved the session on it, so the
    /// next launch continues on the successor's slot and not on the predecessor's.
    pub fn bind(&mut self) -> io::Result<()> {
        if let Some((path, saved)) = &self.unproven {
            crate::run::record_io::atomic_write_private(path, saved)?;
            self.unproven = None;
        }
        Ok(())
    }

    /// Canonical repository checkout recorded for the target's cleanup guards.
    pub fn checkout(&self) -> &Path {
        &self.checkout
    }

    /// Keep the primary placement available to child tools while both Cargo paths use the lease.
    pub fn configure(
        &self,
        command: &mut Command,
        caller: crate::cargo_caller_env::Caller,
        args: &[String],
    ) -> io::Result<()> {
        self.pin.revalidate()?;
        command.envs(cargo_build_target::pinned_environment(&self.pin)?);
        cargo_pool::configure_writer_slot(command, &self.lease.path);
        let running = cargo_pool::busy_slots(&self.pin.primary)?;
        crate::cargo_caller_env::apply(command, caller, args, &self.lease.path, running)
            .map_err(io::Error::other)?;
        crate::priority::apply(command, crate::priority::Class::AGENT);
        Ok(())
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
    pub fn hold(
        state: &Path,
        run: &str,
        target: &Path,
        mut settle: impl FnMut(),
    ) -> io::Result<()> {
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
        let record = owner_record(state, run)?;
        loop {
            settle();
            if owner_finished(&record).unwrap_or(false) {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        touch_run_target(target);
        fs::remove_file(cargo_pool::lease_file_path(target)?)
    }
}

fn owner_record(state: &Path, run: &str) -> io::Result<PathBuf> {
    crate::run::record::run_dir(state, run)
        .map(|dir| dir.join("record.json"))
        .map_err(io::Error::other)
}

fn owner_finished(record: &Path) -> io::Result<bool> {
    match fs::read(record) {
        Ok(bytes) => {
            crate::sweep_runs::finished(&serde_json::from_slice(&bytes).map_err(io::Error::other)?)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

/// Keep the checkout available to idle cleanup after the owner record has aged out.
pub(super) fn bound_checkout(dir: &Path) -> io::Result<Option<PathBuf>> {
    match fs::read(dir.join(CHECKOUT)) {
        Ok(bytes) => Ok(Some(PathBuf::from(OsString::from_vec(bytes)))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Drop for WriterSlot {
    fn drop(&mut self) {
        touch_run_target(&self.lease.path);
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

/// Two spellings of one path (trailing slash, `..`, a symlink alias) are the same path.
fn same_path(a: &Path, b: &Path) -> bool {
    let canonical = |path: &Path| {
        path.canonicalize()
            .unwrap_or_else(|_| path.components().collect::<PathBuf>())
    };
    canonical(a) == canonical(b)
}

/// A mounted fleet session replaces an ambient `CARGO_TARGET_DIR` with the admitted target: only a
/// path of the binding's own pool is kept, as that pool's own spelling. An unmounted host and a
/// hand-run request keep the request as it is; its validation decides.
fn ambient_kept<'a>(
    requested: Option<&'a OsStr>,
    mounted: bool,
    own: &'a [PathBuf],
) -> Option<&'a OsStr> {
    match requested {
        Some(path) if mounted => own
            .iter()
            .find(|own| same_path(Path::new(path), own))
            .map(|own| own.as_os_str()),
        other => other,
    }
}

#[cfg(test)]
#[path = "cargo_writer_slot_tests.rs"]
mod tests;
