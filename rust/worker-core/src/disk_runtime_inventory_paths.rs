//! Map held process paths to the cleanup process's filesystem namespace.
use crate::{
    disk_hygiene::{file_identity, invalid_inventory, HygieneInventory},
    disk_runtime::vanished,
    private_targets::{process_cargo_path, resolve_deleted_path},
    proc_mounts::Mount,
};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};

/// Mount tables (theirs, ours) of a process in another mount namespace than this one.
pub(in crate::disk_runtime) type Foreign = (Vec<Mount>, Vec<Mount>);

/// Return both mount tables when the task sees a different namespace.
pub(super) fn foreign_mounts(pid: &Path) -> io::Result<Option<Foreign>> {
    let theirs = match fs::read_link(pid.join("ns/mnt")) {
        Ok(namespace) => namespace,
        Err(error) if vanished(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    if fs::read_link("/proc/self/ns/mnt")? == theirs {
        return Ok(None);
    }
    let ours = crate::proc_mounts::read(Path::new("/proc/self"))?;
    Ok(Some((crate::proc_mounts::read(pid)?, ours)))
}

/// Insert visible paths, retaining a readable foreign name when its identity is hidden.
pub(super) fn insert_link(
    link: &Path,
    paths: &mut BTreeSet<Vec<u8>>,
    foreign: Option<&Foreign>,
    required: bool,
) -> io::Result<()> {
    let name = match fs::read_link(link) {
        Ok(name) if name.is_absolute() => name,
        Ok(_) => return Ok(()),
        Err(error) if !required && vanished(&error) => return Ok(()),
        Err(error) => return Err(error),
    };
    let meta = match fs::metadata(link) {
        Ok(meta) => meta,
        Err(error) => {
            retain_visible_name(paths, &name);
            return if !required && vanished(&error) {
                Ok(())
            } else {
                Err(error)
            };
        }
    };
    match place(&name, Some(&meta), foreign) {
        Ok(placed) => paths.extend(placed),
        Err(_) => retain_visible_name(paths, &name),
    }
    Ok(())
}

/// Keep the visible foreign spelling and any locally reachable alias as positive evidence.
pub(super) fn retain_visible_name(paths: &mut BTreeSet<Vec<u8>>, name: &Path) {
    let bytes = name.as_os_str().as_bytes();
    let name = Path::new(OsStr::from_bytes(
        bytes.strip_suffix(b" (deleted)").unwrap_or(bytes),
    ));
    paths.insert(name.as_os_str().as_bytes().to_vec());
    let canonical = resolve_deleted_path(name, None).or_else(|error| {
        let (Some(parent), Some(leaf)) = (name.parent(), name.file_name()) else {
            return Err(error);
        };
        parent.canonicalize().map(|directory| directory.join(leaf))
    });
    if let Ok(canonical) = canonical {
        paths.insert(canonical.into_os_string().into_encoded_bytes());
    }
}

/// Keep lexical and filesystem spellings: a symlink can change what `..` names.
pub(super) fn record_absolute_argument(pid: &Path, value: &[u8], row: &mut HygieneInventory) {
    let value = if value.starts_with(b"/") {
        value
    } else {
        value
            .splitn(2, |&byte| byte == b'=')
            .nth(1)
            .unwrap_or(value)
    };
    let path = Path::new(OsStr::from_bytes(value));
    if !path.is_absolute() {
        return;
    }
    let mut lexical = PathBuf::new();
    let mut has_parent = false;
    for part in path.components() {
        if part == Component::ParentDir {
            has_parent = true;
            lexical.pop();
        } else {
            lexical.push(part);
        }
    }
    row.absolute_arguments
        .insert(lexical.into_os_string().into_encoded_bytes());
    match process_cargo_path(pid, path) {
        Ok(path) if !has_parent || path.try_exists().is_ok_and(|exists| exists) => {
            row.absolute_arguments
                .insert(path.into_os_string().into_encoded_bytes());
        }
        _ => row.unresolved_argument |= has_parent,
    }
}

/// The paths in this namespace that a process reference `name` (target metadata `meta`)
/// protects. A name from another mount namespace maps through both mount tables; an object
/// on a device this namespace does not mount is unreachable here and protects nothing.
pub(in crate::disk_runtime) fn place(
    name: &Path,
    meta: Option<&fs::Metadata>,
    foreign: Option<&Foreign>,
) -> io::Result<Vec<Vec<u8>>> {
    let bytes = name.as_os_str().as_bytes();
    let deleted = bytes.strip_suffix(b" (deleted)");
    if deleted.is_some_and(|base| {
        base.starts_with(b"/memfd:") || base.starts_with(b"/SYSV") && !base[1..].contains(&b'/')
    }) {
        return Ok(vec![]);
    }
    let encode = |path: PathBuf| path.into_os_string().into_encoded_bytes();
    if let Some((theirs, ours)) = foreign {
        let base = deleted.map_or(name, |base| Path::new(OsStr::from_bytes(base)));
        let Some(actual) = meta else {
            return Ok(vec![]);
        };
        let Some(hosts) =
            crate::proc_mounts::host_paths(base, file_identity(actual).0, theirs, ours)
        else {
            return Ok(vec![]);
        };
        if hosts.is_empty() {
            return Err(invalid_inventory());
        }
        if deleted.is_some() {
            // A deleted inode may have no verifiable host name. Keep all possible former paths.
            return Ok(hosts.into_iter().map(encode).collect());
        }
        let mut verified = Vec::new();
        for host in hosts {
            if fs::metadata(&host).is_ok_and(|m| file_identity(&m) == file_identity(actual)) {
                verified.push(encode(fs::canonicalize(host)?));
            }
        }
        if verified.is_empty() {
            return Err(invalid_inventory());
        }
        return Ok(verified);
    }
    if let (Some(actual), Ok(named)) = (meta, fs::canonicalize(name)) {
        if file_identity(actual) == file_identity(&fs::metadata(&named)?) {
            return Ok(vec![encode(named)]);
        }
    }
    if let Some(base) = deleted {
        let base = Path::new(OsStr::from_bytes(base));
        let base = resolve_deleted_path(base, meta.map(file_identity))?;
        return Ok(vec![bytes.to_vec(), encode(base)]);
    } else if meta.is_some() {
        return Err(invalid_inventory());
    }
    Ok(vec![])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    /// A parent component can lead into a candidate lexically, physically, or ambiguously.
    #[test]
    fn hand_writer_arguments_keep_both_parent_resolutions() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let target = base.join("target");
        let other = base.join("other");
        for dir in [&target, &other] {
            fs::create_dir_all(dir.join("sub")).unwrap();
            fs::write(dir.join("artifact"), "").unwrap();
        }
        symlink(other.join("sub"), target.join("to-other")).unwrap();
        symlink(target.join("sub"), other.join("to-target")).unwrap();
        for path in [
            target.join("to-other/../artifact"),
            other.join("to-target/../artifact"),
        ] {
            let mut row = HygieneInventory::default();
            record_absolute_argument(
                Path::new("/proc/self"),
                path.as_os_str().as_bytes(),
                &mut row,
            );
            assert!(row.argument_scan_blocks(&target));
            assert!(row.argument_scan_blocks(&other));
            assert!(!row.unresolved_argument);
        }
        let mut row = HygieneInventory::default();
        let missing = other.join("missing/../artifact");
        record_absolute_argument(
            Path::new("/proc/self"),
            missing.as_os_str().as_bytes(),
            &mut row,
        );
        assert!(row.unresolved_argument);
        assert!(row.argument_scan_blocks(&target));
    }

    struct RestorePermissions<'a> {
        path: &'a Path,
        permissions: fs::Permissions,
    }

    impl Drop for RestorePermissions<'_> {
        /// Let the enclosing tempdir remove the fixture even if a probe panics.
        fn drop(&mut self) {
            let _ = fs::set_permissions(self.path, self.permissions.clone());
        }
    }

    /// Readable names remain protective when metadata is denied or the path has been deleted.
    #[test]
    fn foreign_reference_preserves_deleted_names_and_host_aliases() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let physical = root.join("physical");
        fs::create_dir(&physical).unwrap();
        let alias = root.join("alias");
        symlink(&physical, &alias).unwrap();
        let link = root.join("fd");
        symlink(alias.join("artifact (deleted)"), &link).unwrap();
        let mut paths = BTreeSet::new();
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            let _permissions = RestorePermissions {
                path: &physical,
                permissions: physical.metadata().unwrap().permissions(),
            };
            fs::set_permissions(&physical, fs::Permissions::from_mode(0o000)).unwrap();
            assert_eq!(
                fs::metadata(&link).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
            assert!(insert_link(&link, &mut paths, None, false).is_err());
            assert!(paths.contains(alias.join("artifact").as_os_str().as_bytes()));
            assert!(paths.contains(physical.join("artifact").as_os_str().as_bytes()));
        }
        // The link resolves to a real file, but its synthetic mount table cannot place it.
        fs::write(physical.join("artifact (deleted)"), b"held").unwrap();
        let dev = file_identity(&fs::metadata(&link).unwrap()).0;
        let mounts = (
            vec![Mount {
                dev,
                root: "/".into(),
                point: "/outside".into(),
            }],
            vec![Mount {
                dev,
                root: "/".into(),
                point: "/".into(),
            }],
        );
        assert!(place(
            &fs::read_link(&link).unwrap(),
            Some(&fs::metadata(&link).unwrap()),
            Some(&mounts)
        )
        .is_err());
        paths.clear();
        insert_link(&link, &mut paths, Some(&mounts), false).unwrap();
        assert!(paths.contains(alias.join("artifact").as_os_str().as_bytes()));
        assert!(paths.contains(physical.join("artifact").as_os_str().as_bytes()));
    }
}
