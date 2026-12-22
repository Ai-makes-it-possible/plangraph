//! Shared cache paths and the host_ready.py cargo_lease contract.
#[cfg(unix)]
use std::fs::OpenOptions;
use std::{
    env,
    ffi::OsStr,
    fs::File,
    io,
    path::{Path, PathBuf},
};

#[cfg(unix)]
#[path = "cargo_review_target.rs"]
mod review_target;
#[cfg(unix)]
pub use review_target::{
    reclaim_finished_review_target, reclaim_finished_review_target_for, ReviewCargoTarget,
    REVIEW_SCRATCH_PREFIX,
};

pub fn shared_cache_roots() -> io::Result<Vec<PathBuf>> {
    let home =
        env::var_os("HOME").ok_or_else(|| io::Error::other("HOME required for shared caches"))?;
    cache_roots(
        env::var_os("PLANGRAPH_CARGO_TARGET_DIR").as_deref(),
        Path::new(&home),
        &env::current_dir()?,
    )
}

/// `path` and every root are resolved through their existing ancestors (a target that does not
/// exist yet still has its symlinked `TMPDIR` followed), the same way the Python placement
/// resolves them, so seat and hygiene agree on the pool.
pub fn under_roots(path: &Path, roots: &[&Path]) -> bool {
    let resolve = |path: &Path| {
        crate::workspace_launch::resolved(path).unwrap_or_else(|_| path.to_path_buf())
    };
    let resolved = resolve(path);
    roots.iter().any(|root| resolved.starts_with(resolve(root)))
}

#[cfg(target_os = "linux")]
use {crate::cargo_build_target::Placement, std::os::unix::fs::OpenOptionsExt};

#[cfg(target_os = "linux")]
pub struct BuildMount {
    pin: Placement,
    root: File,
}

#[cfg(target_os = "linux")]
impl BuildMount {
    pub fn open(pin: &Placement) -> io::Result<Option<Self>> {
        pin.revalidate()?;
        let Some(mount) = &pin.mount else {
            return Ok(None);
        };
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(mount)
            .map_err(|_| pin.lost_mount())?;
        let (device, inode) = crate::disk_hygiene::file_identity(&root.metadata()?);
        if (Some(device), Some(inode)) != (pin.device, pin.inode) {
            return Err(pin.lost_mount());
        }
        Ok(Some(Self {
            pin: pin.clone(),
            root,
        }))
    }
    pub fn revalidate(&self) -> io::Result<()> {
        self.pin.revalidate()
    }

    pub fn directory(&self, path: &Path) -> io::Result<File> {
        self.pin.revalidate()?;
        let relative = path
            .strip_prefix(self.pin.mount.as_ref().unwrap())
            .map_err(io::Error::other)?;
        let mut dir = self.root.try_clone()?;
        for component in relative.components() {
            let std::path::Component::Normal(part) = component else {
                return Err(self.pin.lost_mount());
            };
            dir = crate::disk_runtime::create_dir_at(&dir, part)?;
            if Some(crate::disk_hygiene::file_identity(&dir.metadata()?).0) != self.pin.device {
                return Err(self.pin.lost_mount());
            }
        }
        Ok(dir)
    }
    pub fn writer_lease(&self) -> io::Result<CacheLease> {
        let target = &self.pin.primary;
        let parent = self.directory(target.parent().unwrap())?;
        self.directory(target)?;
        let anchored = crate::disk_runtime::fd_path(&parent).join(target.file_name().unwrap());
        try_mounted_lease(&anchored, false)?.ok_or_else(writer_busy)
    }
}

#[cfg(target_os = "linux")]
pub fn build_writer_lease(
    pin: &Placement,
    target: &Path,
) -> io::Result<(Option<BuildMount>, CacheLease)> {
    let mount = BuildMount::open(pin)?;
    let lease = mount
        .as_ref()
        .map_or_else(|| writer_lease(target), BuildMount::writer_lease)?;
    Ok((mount, lease))
}

/// The shared target review seats use in place of one configured under the system temp
/// directory, which no cap or trim would cover: `<home>/.cache/plangraph/cargo-target`.
pub fn review_fallback_primary(primary: &Path, home: &Path) -> Option<PathBuf> {
    let roots = [
        Path::new("/tmp"),
        Path::new("/var/tmp"),
        env::temp_dir().as_path(),
    ]
    .map(Path::to_path_buf);
    review_fallback_primary_in(primary, home, &roots)
}

/// As `review_fallback_primary` with explicit temp roots. The classified path is the review
/// pool (`<target>-pool`), the directory the seats' slots are made in, as the Python placement
/// classifies it: a `TMPDIR` that is the pool itself counts, a target beside it does not.
pub fn review_fallback_primary_in(
    primary: &Path,
    home: &Path,
    roots: &[PathBuf],
) -> Option<PathBuf> {
    let pool = crate::cargo_pool::pool_root(primary).ok()?;
    let roots: Vec<&Path> = roots.iter().map(PathBuf::as_path).collect();
    under_roots(&pool, &roots).then(|| default_shared_target(home))
}

/// Check the actual child setting against the host's configured writer target.
pub fn require_writer_target(
    checkout: &Path,
    value: Option<&OsStr>,
    primary: &Path,
) -> io::Result<PathBuf> {
    let refuse = |reason: &str| io::Error::other(format!("CARGO_TARGET_DIR: {reason}"));
    let value = value
        .filter(|value| !value.is_empty())
        .ok_or_else(|| refuse("writer requires an explicit shared target"))?;
    let actual = crate::workspace_launch::resolved(Path::new(value))
        .map_err(|_| refuse("expected an absolute, resolvable shared target"))?;
    let configured = crate::workspace_launch::resolved(primary)
        .map_err(|_| refuse("configured shared target cannot be resolved"))?;
    let cwd = checkout.canonicalize()?;
    let checkout = cwd
        .ancestors()
        .find(|path| path.join(".git").exists())
        .unwrap_or(&cwd);
    if actual.starts_with(checkout) || checkout.starts_with(&actual) {
        return Err(refuse("the writer target overlaps the checkout"));
    }
    if actual != configured || (actual.exists() && !actual.is_dir()) {
        return Err(refuse(
            "writer target must match the configured shared directory",
        ));
    }
    Ok(actual)
}

/// The shared target of a host: `configured` (`PLANGRAPH_CARGO_TARGET_DIR`, `~` and relative paths
/// expanded against `home` and `cwd`) or the default. The one resolver every launcher uses.
pub fn shared_target_from(
    configured: Option<&OsStr>,
    home: &Path,
    cwd: &Path,
) -> io::Result<PathBuf> {
    Ok(cache_roots(configured, home, cwd)?.remove(0))
}

/// The original user-cache target and the fallback when no target is configured.
pub(crate) fn default_shared_target(home: &Path) -> PathBuf {
    home.join(".cache/plangraph/cargo-target")
}

fn cache_roots(configured: Option<&OsStr>, home: &Path, cwd: &Path) -> io::Result<Vec<PathBuf>> {
    let mut target = match configured {
        Some(path) => expand_path_home(Path::new(path), || Ok(home.to_owned()))?,
        None => default_shared_target(home),
    };
    if !target.is_absolute() {
        target = cwd.join(target);
    }
    // Path.absolute() in Python preserves '..' and does not resolve symlinks.
    let plan_order = home.join(".cache/pg-target-po");
    let mut roots = vec![target];
    if roots[0] != plan_order {
        roots.push(plan_order);
    }
    Ok(roots)
}

/// Expand an initial tilde component using the current or named user's home directory.
pub(crate) fn expand_path_home(
    path: &Path,
    current: impl FnOnce() -> io::Result<PathBuf>,
) -> io::Result<PathBuf> {
    if let Some(first) = path.components().next() {
        let first = first.as_os_str();
        if first == "~" {
            return Ok(current()?.join(path.strip_prefix(first).unwrap()));
        } else if let Some(user) = first.to_str().and_then(|s| s.strip_prefix('~')) {
            return Ok(user_home(user)?.join(path.strip_prefix(first).unwrap()));
        }
    }
    Ok(path.to_owned())
}

#[cfg(unix)]
fn user_home(user: &str) -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(user)?;
    let mut buffer = vec![0u8; 16384];
    loop {
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut found = std::ptr::null_mut();
        // SAFETY: all pointers reference writable storage for the supplied sizes;
        // the returned fields remain valid while buffer is alive.
        let result = unsafe {
            libc::getpwnam_r(
                name.as_ptr(),
                pwd.as_mut_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut found,
            )
        };
        if result == libc::ERANGE {
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        if found.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "named user has no home directory",
            ));
        }
        // SAFETY: a successful lookup initialized pwd and its NUL-terminated directory.
        let directory = unsafe { std::ffi::CStr::from_ptr(pwd.assume_init().pw_dir) };
        return Ok(PathBuf::from(OsStr::from_bytes(directory.to_bytes())));
    }
}
#[cfg(not(unix))]
fn user_home(_: &str) -> io::Result<PathBuf> {
    Err(io::Error::other("named home expansion requires Unix"))
}

#[cfg(unix)]
#[derive(Debug)]
pub struct CacheLease(File);
#[cfg(unix)]
impl CacheLease {
    /// Lock an already opened file without waiting.
    pub(crate) fn try_exclusive_file(file: File) -> io::Result<Option<Self>> {
        try_lock_file(file, libc::LOCK_EX)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn file(&self) -> &File {
        &self.0
    }
}

#[cfg(unix)]
impl Drop for CacheLease {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // Closing alone leaves the flock held if a concurrent fork inherited
        // this open file description before exec. End the reclaim lease now.
        // SAFETY: self owns the descriptor and reclaim has finished.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}
#[cfg(unix)]
pub type ExclusiveLease = CacheLease;
#[cfg(not(unix))]
pub type ExclusiveLease = File;
#[cfg(windows)]
#[path = "cargo_cache_windows.rs"]
mod windows;
#[cfg(windows)]
pub use windows::{try_exclusive_lease, try_shared_lease};

/// Nonblocking exclusive flock on <target>.plangraph-lock, also used by Python.
/// Keep the returned guard alive for the entire reclaim; never unlink the lock.
#[cfg(unix)]
pub fn try_exclusive_lease(target: &Path) -> io::Result<Option<ExclusiveLease>> {
    try_lease(target, libc::LOCK_EX, false, true)
}

/// Nonblocking shared flock on the same lock file: held by every user of the target, refused
/// only while reclaim holds the exclusive one.
#[cfg(unix)]
pub fn try_shared_lease(target: &Path) -> io::Result<Option<ExclusiveLease>> {
    try_lease(target, libc::LOCK_SH, false, true)
}

/// Guard a writer from start through child exit using the same lease as preflight.
#[cfg(target_os = "linux")]
pub fn writer_lease(target: &Path) -> io::Result<CacheLease> {
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("cache root needs a parent"))?;
    std::fs::create_dir_all(parent)?;
    try_lease(target, libc::LOCK_SH, false, true)?.ok_or_else(writer_busy)
}

#[cfg(target_os = "linux")]
fn writer_busy() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "CARGO_TARGET_DIR: shared cache is being reclaimed",
    )
}

#[cfg(target_os = "linux")]
/// Acquire a shared or exclusive lease for a verified target on a mounted filesystem.
pub(crate) fn try_mounted_lease(target: &Path, exclusive: bool) -> io::Result<Option<CacheLease>> {
    let mode = if exclusive {
        libc::LOCK_EX
    } else {
        libc::LOCK_SH
    };
    try_lease(target, mode, true, true)
}

/// Honor an existing producer lease without leaving a lock file in an unmanaged checkout.
/// An absent lock is allowed and a held lock returns `WouldBlock`.
#[cfg(target_os = "linux")]
pub(crate) fn try_existing_exclusive_lease(target: &Path) -> io::Result<Option<CacheLease>> {
    match try_lease(target, libc::LOCK_EX, true, false) {
        Ok(None) => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "Cargo target is leased",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result,
    }
}

/// Resolve the lease filename shared with the Cargo cache's other callers.
pub fn lease_lock_path(target: &Path) -> io::Result<PathBuf> {
    let mut name = target
        .components()
        .next_back()
        .map(|c| c.as_os_str())
        .filter(|name| *name != std::ffi::OsStr::new("/"))
        .ok_or_else(|| io::Error::other("cache root needs a name"))?
        .to_os_string();
    name.push(".plangraph-lock");
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("cache root needs a parent"))?;
    Ok(parent.join(name))
}

/// Resolve the owning directory without following a redirected target leaf.
pub fn physical_target(target: &Path) -> io::Result<PathBuf> {
    let target = std::path::absolute(target)?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other("cache root needs a name"))?;
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("cache root needs a parent"))?;
    let physical = crate::workspace_launch::resolved(parent)
        .map_err(io::Error::other)?
        .join(name);
    match physical.symlink_metadata() {
        Ok(info) if !info.is_dir() || info.file_type().is_symlink() => Err(io::Error::other(
            "Cargo target leaf must be a plain directory",
        )),
        Ok(_) => Ok(physical),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(physical),
        Err(error) => Err(error),
    }
}

/// Try the cleanup lock with the existing mount anchor for a mounted build.
pub fn try_preflight_lease(
    target: &Path,
    pin: &crate::cargo_build_target::Placement,
) -> io::Result<Option<ExclusiveLease>> {
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("cache root needs a parent"))?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other("cache root needs a name"))?;
    #[cfg(target_os = "linux")]
    if pin.mount.is_some()
        && pin
            .primary
            .parent()
            .is_some_and(|root| parent.starts_with(root))
    {
        let mount = BuildMount::open(pin)?.ok_or_else(|| pin.lost_mount())?;
        let parent = mount.directory(parent)?;
        let anchored = crate::disk_runtime::fd_path(&parent).join(name);
        let lease = try_mounted_lease(&anchored, true)?;
        mount.revalidate()?;
        return Ok(lease);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = name;
    if pin.mount.is_some() {
        pin.revalidate()?;
    }
    std::fs::create_dir_all(parent)?;
    try_exclusive_lease(target)
}

#[cfg(unix)]
/// Open and lock a target sidecar. Mounted leases reject redirected or non-regular files.
fn try_lease(
    target: &Path,
    mode: libc::c_int,
    #[allow(unused_variables)] mounted: bool,
    create: bool,
) -> io::Result<Option<CacheLease>> {
    let path = lease_lock_path(target)?;
    #[cfg(target_os = "linux")]
    let parent = path.parent().expect("lease path has a parent");
    let mut options = OpenOptions::new();
    options.read(true).append(true).create(create);
    #[cfg(target_os = "linux")]
    if mounted {
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let lease = options.open(&path)?;
    #[cfg(target_os = "linux")]
    if mounted {
        let metadata = lease.metadata()?;
        if !metadata.is_file()
            || crate::disk_hygiene::file_identity(&metadata).0
                != crate::disk_hygiene::file_identity(&parent.metadata()?).0
        {
            return Err(io::Error::other("unsafe build cache lock"));
        }
    }
    try_lock_file(lease, mode)
}

#[cfg(unix)]
fn try_lock_file(lease: File, mode: libc::c_int) -> io::Result<Option<CacheLease>> {
    use std::os::fd::AsRawFd;
    // SAFETY: lease owns a valid descriptor; flock does not retain pointers.
    if unsafe { libc::flock(lease.as_raw_fd(), mode | libc::LOCK_NB) } == 0 {
        return Ok(Some(CacheLease(lease)));
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::WouldBlock {
        Ok(None)
    } else {
        Err(error)
    }
}
#[cfg(not(any(unix, windows)))]
pub fn try_exclusive_lease(_: &Path) -> io::Result<Option<ExclusiveLease>> {
    Err(io::Error::other("disk hygiene requires a Unix host"))
}
#[cfg(not(any(unix, windows)))]
pub fn try_shared_lease(_: &Path) -> io::Result<Option<ExclusiveLease>> {
    Err(io::Error::other("cargo pool leases require a Unix host"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(target_os = "linux")]
    fn completed_review_target_preserves_a_lease_and_refuses_mounts() {
        use crate::reap_journal::with_inventory;
        let fixture =
            crate::run::record_io::private_temp_dir(&env::temp_dir(), "review-test-", "").unwrap();
        let run = fixture.path().canonicalize().unwrap();
        let state = run.join("state");
        let target = run.join("cargo-target");
        let mount = target.join("nested");
        std::fs::create_dir_all(&mount).unwrap();
        let payload = mount.join("keep");
        std::fs::write(&payload, "fixture").unwrap();
        let original = target.symlink_metadata().unwrap();
        let reclaim = || {
            crate::disk_runtime::test_support::with_current_process(|| {
                reclaim_finished_review_target_for(&run, &target, &original, None, Some(&state))
            })
        };

        let lease = try_shared_lease(&target).unwrap().unwrap();
        assert!(!reclaim().unwrap());
        drop(lease);
        with_inventory(Some(vec![mount]), || {
            assert!(reclaim().unwrap_err().to_string().contains("mount inside"));
        });
        with_inventory(None, || {
            assert!(reclaim().unwrap_err().to_string().contains("unreadable"));
        });
        assert_eq!(std::fs::read_to_string(&payload).unwrap(), "fixture");
        let open_file = File::open(&payload).unwrap();
        assert!(!reclaim().unwrap());
        assert!(payload.exists());
        drop(open_file);
        assert!(!state.join("cleanup.ndjson").exists());
        assert!(reclaim().unwrap());
        assert!(!target.exists());
        assert!(run.join("cargo-target.plangraph-lock").exists());
        let journal = std::fs::read_to_string(state.join("cleanup.ndjson")).unwrap();
        assert!(journal.contains("\"event\":\"removed\""));
    }

    /// A failed probe retains the target until a complete inventory can prove it idle.
    #[test]
    #[cfg(target_os = "linux")]
    fn completed_review_target_requires_complete_process_evidence() {
        use crate::disk_hygiene::HygieneInventory;
        use std::{fs, os::fd::AsRawFd, process::Command};

        const FIXTURE: &str = "PG_REVIEW_PROCESS_EVIDENCE_FIXTURE";
        if let Some(root) = env::var_os(FIXTURE) {
            let root = PathBuf::from(root);
            let target = root.join("cargo-target");
            let original = target.symlink_metadata().unwrap();
            let idle_target = root.join("plangraph-claude-review-idle/cargo-target");
            let idle_original = idle_target.symlink_metadata().unwrap();
            let state = root.join("state");
            let hygiene = root.join("reader.hygiene");
            let remove = |path, metadata| {
                reclaim_finished_review_target_for(&root, path, metadata, None, Some(&state))
                    .unwrap()
            };
            let publish = |inventory: &HygieneInventory| {
                fs::write(&hygiene, serde_json::to_vec(inventory).unwrap()).unwrap();
            };
            let open = File::open(idle_target.join("output")).unwrap();
            let open_path = fs::read_link(format!("/proc/self/fd/{}", open.as_raw_fd())).unwrap();
            let mut inventory = HygieneInventory::default();
            inventory
                .open_paths
                .insert(open_path.into_os_string().into_encoded_bytes());
            publish(&inventory);
            assert!(
                !remove(&idle_target, &idle_original),
                "a reported open file keeps the otherwise unreserved target"
            );
            drop(open);
            inventory.open_paths.clear();
            fs::remove_file(&hygiene).unwrap();
            let removed = remove(&idle_target, &idle_original);
            println!("unavailable hygiene evidence: unproven target removed={removed}");
            assert!(
                !removed,
                "a scratch path does not prove the child was reaped"
            );

            let legacy = serde_json::to_vec(&(Vec::<PathBuf>::new(), true)).unwrap();
            fs::write(root.join("reader.json"), &legacy).unwrap();
            let reply = Command::new(root.join("reader"))
                .arg("--references")
                .output()
                .unwrap();
            assert!(reply.status.success(), "{reply:?}");
            assert_eq!(reply.stdout, legacy);
            assert!(
                !remove(&target, &original),
                "legacy paths cannot rule out an environment reservation"
            );
            fs::write(&hygiene, b"invalid inventory").unwrap();
            assert!(
                !remove(&idle_target, &idle_original),
                "malformed hygiene evidence keeps the otherwise idle target"
            );
            assert!(!state.join("cleanup.ndjson").exists());

            let active = env::var_os("CARGO_TARGET_DIR").unwrap();
            assert_eq!(Path::new(&active), target);
            inventory.cargo_targets.insert(active.into_encoded_bytes());
            publish(&inventory);
            assert!(
                !remove(&target, &original),
                "a known environment reservation keeps the target"
            );

            let retry = root.join("reader.retry");
            fs::write(&retry, []).unwrap();
            assert!(
                remove(&idle_target, &idle_original),
                "a complete follow-up inventory lets the finished seat reclaim its idle target",
            );
            assert!(
                !retry.exists(),
                "the reader exercised the failed first probe"
            );
            assert!(!idle_target.exists());
            assert!(target.exists());
            return;
        }

        let fixture =
            crate::run::record_io::private_temp_dir(&env::temp_dir(), "review-reader-", "")
                .unwrap();
        let root = fixture.path().canonicalize().unwrap();
        fs::create_dir(root.join("cargo-target")).unwrap();
        let idle_target = root.join("plangraph-claude-review-idle/cargo-target");
        fs::create_dir_all(&idle_target).unwrap();
        fs::write(idle_target.join("output"), b"review output").unwrap();
        let reader = crate::executable_test_support::write_ready_script(
            &root,
            "reader",
            "#!/bin/sh\ncase \"$1\" in\n--references) exec cat \"$0.json\";;\n--hygiene-references)\n  if [ -f \"$0.retry\" ]; then rm \"$0.retry\"; exit 2; fi\n  exec cat \"$0.hygiene\";;\n*) exit 2;;\nesac\n",
        );
        let module = module_path!().split_once("::").unwrap().1;
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::completed_review_target_requires_complete_process_evidence"),
            ])
            .env(FIXTURE, &root)
            .env("CARGO_TARGET_DIR", root.join("cargo-target"))
            .env("PG_PROCESS_INVENTORY", "reader")
            .env("PG_PROCESS_CWD_READER", reader)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("running 1 test"),
            "{stdout}"
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn writer_lease_allows_another_writer_and_protects_from_cleanup() {
        let parent = tempfile::tempdir().unwrap();
        let cache = parent.path().join("target");
        let first = writer_lease(&cache).unwrap();
        let second = writer_lease(&cache).unwrap();
        assert!(try_exclusive_lease(&cache).unwrap().is_none());
        drop(first);
        assert!(try_exclusive_lease(&cache).unwrap().is_none());
        drop(second);
        let cleanup = try_exclusive_lease(&cache).unwrap().unwrap();
        assert_eq!(
            writer_lease(&cache).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(cleanup);
        assert!(writer_lease(&cache).is_ok());
    }
    #[test]
    #[cfg(unix)]
    fn reclaim_releases_lease_even_with_an_inherited_descriptor() {
        let parent = tempfile::tempdir().unwrap();
        let cache = parent.path().join("target");
        let lease = try_exclusive_lease(&cache).unwrap().unwrap();
        // dup and fork share the same open file description. Model a concurrent
        // spawn retaining it before exec closes its CLOEXEC descriptors.
        let inherited = lease.0.try_clone().unwrap();
        assert!(try_exclusive_lease(&cache).unwrap().is_none());
        drop(lease);
        assert!(try_exclusive_lease(&cache).unwrap().is_some());
        drop(inherited);
    }
    #[test]
    fn roots_match_host_ready_defaults_overrides_and_expanduser() {
        let home = Path::new("/srv/fixture-home");
        let cwd = Path::new("/work/tree");
        for (value, expected) in [
            (None, "/srv/fixture-home/.cache/plangraph/cargo-target"),
            (Some("~/shared"), "/srv/fixture-home/shared"),
            (Some("/mnt/cache"), "/mnt/cache"),
            (Some("relative/cache"), "/work/tree/relative/cache"),
            (Some(""), "/work/tree/"),
        ] {
            let roots = cache_roots(value.map(OsStr::new), home, cwd).unwrap();
            assert_eq!(
                roots,
                vec![PathBuf::from(expected), home.join(".cache/pg-target-po")]
            );
        }
        assert_eq!(
            cache_roots(Some(OsStr::new("~/.cache/pg-target-po")), home, cwd)
                .unwrap()
                .len(),
            1
        );
        #[cfg(unix)]
        assert_eq!(
            cache_roots(Some(OsStr::new("~root/cache")), home, cwd).unwrap()[0],
            user_home("root").unwrap().join("cache")
        );
    }
}
