//! Programs built from one protected commit, kept for the next publication of the same commit,
//! and the private folders they are built in.
//!
//! One entry is one folder: the program, its digest and the key it was built under, made under a
//! temporary name and published by one rename. A second writer of the same entry finds the name
//! taken and drops its own folder. An entry is used only when every check holds on this reuse:
//! the folders and files are the user's own, private, not links, the key is the present one and
//! the program hashes to the digest stored beside it. Anything else is no entry, and the program
//! is built anew.
#[cfg(unix)]
use crate::run::record_io::{create_private_dir, private_temp_dir};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::{
    fs,
    fs::Metadata,
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    process::Command,
    time::{Duration, SystemTime},
};

/// The folder beside the writer build target that holds every entry and every build folder.
const FOLDER: &str = "writer-publication-programs";
/// Entries kept, the most recently used first.
#[cfg(unix)]
pub(super) const KEEP: usize = 8;
/// An entry unused for this long is removed, whatever the number.
#[cfg(unix)]
const MAX_AGE: Duration = Duration::from_secs(14 * 86_400);
/// A folder of an unfinished build or entry older than this is a leftover.
#[cfg(unix)]
const LEFTOVER: Duration = Duration::from_secs(86_400);
#[cfg(unix)]
const VERSION_LIMIT: Duration = Duration::from_secs(20);

pub(super) struct Cache {
    root: PathBuf,
    commit: String,
    key: Option<String>,
}

impl Cache {
    /// The cache beside the build target `target` for one protected commit. `key` names
    /// everything that decides what the build produces, or is `None` when that cannot be known:
    /// nothing is then reused or kept.
    pub(super) fn beside(target: &Path, commit: &str, key: Option<&[u8]>) -> Option<Self> {
        let parent = target.parent().filter(|parent| parent.is_dir())?;
        Some(Self {
            root: parent.join(FOLDER),
            commit: commit.to_owned(),
            key: key.map(|key| format!("{:x}", Sha256::digest(key))),
        })
    }

    /// A folder for one build, private to this user, made inside the cache folder (on the
    /// drive the leased target uses) and removed when dropped.
    #[cfg(unix)]
    pub(super) fn build_dir(&self) -> Option<tempfile::TempDir> {
        self.ensure_root()?;
        private_temp_dir(&self.root, ".build-", "").ok()
    }

    #[cfg(not(unix))]
    pub(super) fn build_dir(&self) -> Option<tempfile::TempDir> {
        None
    }

    /// The cache folder, made when it is missing and checked when it is there: nothing is made
    /// through a link or in a folder of another user.
    #[cfg(unix)]
    fn ensure_root(&self) -> Option<()> {
        match fs::symlink_metadata(&self.root) {
            Ok(meta) => own_folder(&meta).then_some(()),
            Err(_) => match create_private_dir(&self.root) {
                Ok(()) => Some(()),
                // Another writer made it first: it is used when it passes the same checks.
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    fs::symlink_metadata(&self.root)
                        .ok()
                        .filter(own_folder)
                        .map(|_| ())
                }
                Err(_) => None,
            },
        }
    }

    fn entry(&self, name: &str) -> Option<PathBuf> {
        let key = self.key.as_deref()?;
        Some(
            self.root
                .join(format!("{}-{}-{name}", self.commit, &key[..16])),
        )
    }

    /// A private copy of the program kept for this commit and key, or `None` when there is none
    /// that passes every check.
    #[cfg(unix)]
    pub(super) fn take(&self, name: &str, stage: Option<&Path>) -> Option<tempfile::TempPath> {
        let mut builder = tempfile::Builder::new();
        builder
            .prefix("pg-executable-")
            .suffix(std::env::consts::EXE_SUFFIX);
        let mut staged = stage
            .map_or_else(|| builder.tempfile(), |dir| builder.tempfile_in(dir))
            .ok()?;
        self.copy_checked(name, &mut staged)?;
        staged.flush().ok()?;
        // The program keeps the mode it was built with.
        let mode = fs::metadata(self.entry(name)?.join(name))
            .ok()?
            .permissions();
        fs::set_permissions(staged.path(), mode).ok()?;
        if let Ok(folder) = fs::File::open(self.entry(name)?) {
            let _ = folder.set_modified(SystemTime::now());
        }
        // A warm key is reused again and again: the limits hold on a reuse as on a build.
        self.prune();
        Some(staged.into_temp_path())
    }

    /// Stream the program of an entry into `out` after every check of the entry, the digest last.
    #[cfg(unix)]
    fn copy_checked(&self, name: &str, out: &mut dyn Write) -> Option<()> {
        fs::symlink_metadata(&self.root).ok().filter(own_folder)?;
        let entry = self.entry(name)?;
        let folder = fs::symlink_metadata(&entry).ok().filter(own_folder)?;
        if SystemTime::now()
            .duration_since(folder.modified().ok()?)
            .is_ok_and(|age| age > MAX_AGE)
        {
            return None;
        }
        let private = |file: &str| {
            fs::symlink_metadata(entry.join(file))
                .ok()
                .filter(own_file)
                .map(|_| entry.join(file))
        };
        let listed = fs::symlink_metadata(private(name)?).ok()?;
        // A program that lost its execute bit is no entry: reuse would stage a file that cannot run.
        if listed.mode() & 0o100 == 0 {
            return None;
        }
        let key = fs::read_to_string(private("key")?).ok()?;
        if key.trim() != self.key.as_deref()? {
            return None;
        }
        let expected = fs::read_to_string(private("digest")?)
            .ok()?
            .trim()
            .to_owned();
        let mut input = fs::File::open(entry.join(name)).ok()?;
        let opened = input.metadata().ok()?;
        if (opened.dev(), opened.ino()) != (listed.dev(), listed.ino()) {
            return None;
        }
        let mut hash = Sha256::new();
        let mut bytes = [0; 64 * 1024];
        loop {
            let count = input.read(&mut bytes).ok()?;
            if count == 0 {
                break;
            }
            hash.update(&bytes[..count]);
            out.write_all(&bytes[..count]).ok()?;
        }
        (format!("{:x}", hash.finalize()) == expected).then_some(())
    }

    /// Keep a copy of a program just built from this commit, and remove the entries past the
    /// number and the age. A copy that cannot be kept safely is not kept.
    #[cfg(unix)]
    pub(super) fn keep(&self, name: &str, program: &Path) {
        let _ = self.store(name, program);
        self.prune();
    }

    /// Publish a whole entry by one rename. An entry already there that passes every check is
    /// the other writer's and stays; one that does not is removed and replaced once.
    #[cfg(unix)]
    fn store(&self, name: &str, program: &Path) -> Option<()> {
        let entry = self.entry(name)?;
        self.ensure_root()?;
        let folder = private_temp_dir(&self.root, ".entry-", "").ok()?;
        let mut input = fs::File::open(program).ok()?;
        let mut output = fs::File::create_new(folder.path().join(name)).ok()?;
        let mut hash = Sha256::new();
        let mut bytes = [0; 64 * 1024];
        loop {
            let count = input.read(&mut bytes).ok()?;
            if count == 0 {
                break;
            }
            hash.update(&bytes[..count]);
            output.write_all(&bytes[..count]).ok()?;
        }
        output
            .set_permissions(input.metadata().ok()?.permissions())
            .ok()?;
        drop(output);
        for (file, text) in [
            ("digest", format!("{:x}\n", hash.finalize())),
            ("key", format!("{}\n", self.key.as_deref()?)),
        ] {
            fs::write(folder.path().join(file), text).ok()?;
            fs::set_permissions(folder.path().join(file), fs::Permissions::from_mode(0o600))
                .ok()?;
        }
        // Every publication and replacement is made under one lock: an entry that is valid is
        // never removed, and an invalid one is removed only by the writer that then publishes.
        let _lock = self.lock()?;
        if fs::rename(folder.path(), &entry).is_ok() || self.valid(name) {
            return Some(());
        }
        if self.valid(name) {
            return Some(());
        }
        let _ = fs::remove_dir_all(&entry);
        fs::rename(folder.path(), &entry).ok()
    }

    /// Whether the entry of `name` passes every check.
    #[cfg(unix)]
    fn valid(&self, name: &str) -> bool {
        self.copy_checked(name, &mut std::io::sink()).is_some()
    }

    /// The lock that orders the replacement of invalid entries, held until the file is dropped.
    #[cfg(unix)]
    fn lock(&self) -> Option<fs::File> {
        use std::os::fd::AsRawFd;
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(self.root.join(".lock"))
            .ok()?;
        // SAFETY: `flock` only takes the open descriptor this function owns.
        (unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0).then_some(file)
    }

    /// Remove every entry beyond the `KEEP` most recently used, every one not used within
    /// `MAX_AGE`, and the leftovers of builds and entries that never finished.
    #[cfg(unix)]
    fn prune(&self) {
        // Nothing is listed or removed below a root that is a link, another user's or open.
        if fs::symlink_metadata(&self.root)
            .ok()
            .filter(own_folder)
            .is_none()
        {
            return;
        }
        // Selection and removal happen under the lock that orders replacements: an entry
        // chosen as expired is not replaced by a writer before it is removed.
        let Some(_lock) = self.lock() else { return };
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        let now = SystemTime::now();
        let mut kept: Vec<(SystemTime, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some(meta) = fs::symlink_metadata(entry.path()).ok().filter(own_folder) else {
                continue;
            };
            let Ok(used) = meta.modified() else { continue };
            let age = now.duration_since(used).unwrap_or_default();
            if is_entry_name(&name) {
                kept.push((used, entry.path()));
            } else if (name.starts_with(".build-") || name.starts_with(".entry-")) && age > LEFTOVER
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        kept.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        for (index, (used, path)) in kept.into_iter().enumerate() {
            let old = now.duration_since(used).is_ok_and(|age| age > MAX_AGE);
            if old || index >= KEEP {
                let _ = fs::remove_dir_all(path);
            }
        }
    }

    #[cfg(not(unix))]
    pub(super) fn take(&self, _name: &str, _stage: Option<&Path>) -> Option<tempfile::TempPath> {
        None
    }

    #[cfg(not(unix))]
    pub(super) fn keep(&self, _name: &str, _program: &Path) {}
}

/// Everything that decides what a build of the checkout at `root` under `cargo` produces: the
/// effective settings of the command, `cargo -vV` and `rustc -vV` of the compiler it really
/// uses, and every Cargo configuration file that applies. `None` when any of it cannot be read.
#[cfg(unix)]
pub(super) fn inputs_of(cargo: &Command, root: &Path) -> Option<(Vec<u8>, Vec<u8>)> {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    let mut settings: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
    for (name, value) in cargo.get_envs() {
        match value {
            Some(value) => settings.insert(name.to_owned(), value.to_owned()),
            None => settings.remove(name),
        };
    }
    let mut key = Vec::new();
    let mut stamp = Vec::new();
    let mut add = |label: &str, bytes: &[u8]| {
        key.extend_from_slice(format!("{label}:{}:", bytes.len()).as_bytes());
        key.extend_from_slice(bytes);
        key.push(b'\n');
    };
    // The target folders differ on every build; everything else that names Cargo or the
    // compiler (wrappers, target, flags, profiles, toolchain) counts.
    for (name, value) in &settings {
        let text = name.to_string_lossy();
        let counts = (text.starts_with("CARGO") || text.starts_with("RUST"))
            && !matches!(
                &*text,
                "CARGO_TARGET_DIR"
                    | "CARGO_BUILD_BUILD_DIR"
                    | "RUST_BACKTRACE"
                    | "RUST_LIB_BACKTRACE"
                    | "RUST_LOG"
            );
        if counts {
            add(&text, value.as_encoded_bytes());
        }
    }
    let version = |program: &std::ffi::OsStr| -> Option<Vec<u8>> {
        let mut command = Command::new(program);
        command.arg("-vV").current_dir(root);
        for (name, value) in cargo.get_envs() {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        let output =
            crate::host_command::capture_with_environment(&mut command, VERSION_LIMIT).ok()?;
        let mut text = output.stdout;
        text.extend_from_slice(&output.stderr);
        (output.status.success() && !text.is_empty()).then_some(text)
    };
    add("cargo", &version(cargo.get_program())?);
    let rustc = ["RUSTC", "CARGO_BUILD_RUSTC"]
        .into_iter()
        .find_map(|name| settings.get(std::ffi::OsStr::new(name)).cloned())
        .unwrap_or_else(|| "rustc".into());
    add("rustc", &version(&rustc)?);
    // Wrappers run in place of, or before, the compiler: their programs are part of the key.
    let mut wrappers: Vec<(std::ffi::OsString, PathBuf)> = [
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
    ]
    .into_iter()
    .filter_map(|name| settings.get(std::ffi::OsStr::new(name)))
    .filter(|value| !value.is_empty())
    .map(|value| (value.clone(), root.to_owned()))
    .collect();
    let home = settings
        .get(std::ffi::OsStr::new("CARGO_HOME"))
        // Cargo runs in the checkout: a relative home is taken from there.
        .map(|home| root.join(home))
        .or_else(|| {
            settings
                .get(std::ffi::OsStr::new("HOME"))
                .map(|home| Path::new(home).join(".cargo"))
        });
    let mut files: Vec<PathBuf> = root
        .ancestors()
        .map(|folder| folder.join(".cargo"))
        .chain(home)
        .flat_map(|folder| [folder.join("config.toml"), folder.join("config")])
        .collect();
    let mut seen = 0;
    while seen < files.len() {
        let file = files[seen].clone();
        seen += 1;
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        // A file inside the checkout is named by its place in it: the checkout's own folder
        // is new on every preparation.
        let label = match file.strip_prefix(root) {
            Ok(inside) => format!("checkout:{}", inside.display()),
            Err(_) => file.to_string_lossy().into_owned(),
        };
        add(&label, &Sha256::digest(&bytes));
        let meta = fs::metadata(&file).ok()?;
        stamp.extend(format!("{label}:{}:{:?}\n", meta.len(), meta.modified().ok()?).bytes());
        // A configuration file can include others, relative to its own folder.
        if let Ok(value) = std::str::from_utf8(&bytes).ok()?.parse::<toml::Table>() {
            // A compiler named by the configuration is not the one probed: no reuse.
            if value
                .get("build")
                .and_then(|build| build.get("rustc"))
                .is_some()
            {
                return None;
            }
            for name in ["rustc-wrapper", "rustc-workspace-wrapper"] {
                match value.get("build").and_then(|build| build.get(name)) {
                    // Cargo takes a relative wrapper from the folder above the config's folder.
                    Some(toml::Value::String(program)) => wrappers.push((
                        program.into(),
                        file.parent()
                            .and_then(Path::parent)
                            .unwrap_or(root)
                            .to_owned(),
                    )),
                    Some(_) => return None,
                    None => {}
                }
            }
            let folder = file.parent()?;
            let listed = match value.get("include") {
                Some(toml::Value::Array(items)) => items.clone(),
                Some(other) => vec![other.clone()],
                None => Vec::new(),
            };
            for item in listed {
                let path = match &item {
                    toml::Value::String(path) => path.as_str(),
                    toml::Value::Table(table) => table.get("path")?.as_str()?,
                    _ => return None,
                };
                if files.len() > 64 {
                    return None;
                }
                files.push(folder.join(path));
            }
        } else {
            return None;
        }
    }
    for (wrapper, base) in &wrappers {
        let program = wrapper_program(wrapper, settings.get(std::ffi::OsStr::new("PATH")), base)?;
        add(
            &format!("wrapper:{}", wrapper.to_string_lossy()),
            &Sha256::digest(fs::read(program).ok()?),
        );
    }
    Some((key, stamp))
}

/// The program a wrapper names as Cargo starts it: a path with a folder from the checkout Cargo
/// runs in, else the first executable file on `path`.
#[cfg(unix)]
fn wrapper_program(
    program: &std::ffi::OsStr,
    path: Option<&std::ffi::OsString>,
    root: &Path,
) -> Option<PathBuf> {
    let runs = |candidate: &PathBuf| {
        fs::metadata(candidate).is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0)
    };
    let program = Path::new(program);
    if program.components().count() > 1 {
        return Some(root.join(program)).filter(runs);
    }
    // Cargo runs in the checkout: a relative entry of PATH is taken from there.
    std::env::split_paths(path?)
        .map(|folder| root.join(folder).join(program))
        .find(runs)
}

/// The key alone.
#[cfg(all(test, unix))]
pub(super) fn key_of(cargo: &Command, root: &Path) -> Option<Vec<u8>> {
    inputs_of(cargo, root).map(|(key, _)| key)
}

#[cfg(not(unix))]
pub(super) fn inputs_of(_: &std::process::Command, _: &Path) -> Option<(Vec<u8>, Vec<u8>)> {
    None
}

/// The name of an entry this cache made: a commit, 16 hexadecimal digits of the key and the
/// program. Anything else in the folder is not ours to remove.
#[cfg(unix)]
fn is_entry_name(name: &str) -> bool {
    let hex = |text: &str| text.bytes().all(|b| b.is_ascii_hexdigit());
    let mut parts = name.splitn(3, '-');
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(commit), Some(key), Some(program))
            if matches!(commit.len(), 40 | 64)
                && hex(commit)
                && key.len() == 16
                && hex(key)
                && !program.is_empty()
    )
}

/// A real folder (no link) of this user that nobody else can enter or change.
#[cfg(unix)]
fn own_folder(meta: &Metadata) -> bool {
    // SAFETY: `geteuid` only reads the process's credentials.
    meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o777 == 0o700
}

/// A plain file (no link, no second name) of this user. Nobody else reaches it: its folder is
/// checked to be this user's own and closed to everyone else.
#[cfg(unix)]
fn own_file(meta: &Metadata) -> bool {
    // SAFETY: `geteuid` only reads the process's credentials.
    meta.is_file() && meta.nlink() == 1 && meta.uid() == unsafe { libc::geteuid() }
}

#[cfg(all(test, unix))]
#[path = "writer_publish_cache_tests.rs"]
mod tests;
