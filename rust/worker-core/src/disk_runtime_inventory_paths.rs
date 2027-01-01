//! Map held process paths to the cleanup process's filesystem namespace.
use crate::{
    disk_hygiene::{file_identity, invalid_inventory, HygieneInventory},
    disk_runtime::vanished,
    private_targets::{absolute_process_path, resolve_deleted_path, resolve_process_path},
    proc_mounts::{host_paths, mount_for_path, Mount},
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
pub(super) fn record_argument(
    pid: &Path,
    value: &[u8],
    row: &mut HygieneInventory,
    mounts: Option<&Foreign>,
) {
    let value = match value.iter().position(|&byte| matches!(byte, b'=' | b'/')) {
        Some(index) if value[index] == b'=' => &value[index + 1..],
        _ => value,
    };
    if value.is_empty() {
        return;
    }
    let value = Path::new(OsStr::from_bytes(value));
    let Ok(path) = absolute_process_path(pid, value) else {
        row.unresolved_argument |= value.components().any(|part| part == Component::ParentDir);
        return;
    };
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
    // Retain lexical aliases that the scan can confirm exist under a configured root.
    let translated = mounts.and_then(|(theirs, ours)| {
        let mount = mount_for_path(theirs, &lexical)?;
        host_paths(&lexical, mount.dev, theirs, ours)
    });
    if let Some(hosts) = translated {
        row.absolute_arguments.extend(
            hosts
                .into_iter()
                .map(|host| host.into_os_string().into_encoded_bytes()),
        );
    }
    row.absolute_arguments
        .insert(lexical.into_os_string().into_encoded_bytes());
    let resolved = resolve_process_path(pid, &path, |name, meta| {
        match place(name, Some(meta), mounts) {
            Ok(paths) if !paths.is_empty() => Ok(paths),
            _ if mounts.is_some() => place(name, Some(meta), None),
            result => result,
        }
    });
    let mut found = false;
    if let Ok((prefixes, suffix)) = resolved {
        for prefix in prefixes {
            let mut host = PathBuf::from(OsStr::from_bytes(&prefix));
            if !suffix.as_os_str().is_empty() {
                host.push(&suffix);
            }
            if !has_parent || host.try_exists().is_ok_and(|exists| exists) {
                row.absolute_arguments
                    .insert(host.into_os_string().into_encoded_bytes());
                found = true;
            }
        }
    }
    row.unresolved_argument |= has_parent && !found;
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
#[path = "disk_runtime_inventory_paths/tests/parked_argument.rs"]
mod parked_argument;

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    /// A process in a clone can name its artifact relative to its cwd.
    #[test]
    fn hand_writer_argument_resolves_the_process_cwd() {
        let temp = tempfile::tempdir().unwrap();
        let clone = temp.path().canonicalize().unwrap();
        let target = clone.join("target/debug");
        fs::create_dir_all(&target).unwrap();
        let artifact = target.join("artifact");
        fs::write(&artifact, b"keep").unwrap();
        let with_equals = target.join("artifact=data");
        fs::write(&with_equals, b"keep").unwrap();
        let pid = clone.join("proc");
        fs::create_dir(&pid).unwrap();
        symlink("/", pid.join("root")).unwrap();
        symlink(&clone, pid.join("cwd")).unwrap();
        let mut row = HygieneInventory::default();
        record_argument(&pid, b"target/debug/artifact", &mut row, None);
        assert!(row
            .absolute_arguments
            .contains(artifact.as_os_str().as_bytes()));
        record_argument(&pid, b"--output=target/debug/artifact=data", &mut row, None);
        record_argument(&pid, b"target/debug/artifact=data", &mut row, None);
        assert!(row
            .absolute_arguments
            .contains(with_equals.as_os_str().as_bytes()));
    }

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
            record_argument(
                Path::new("/proc/self"),
                path.as_os_str().as_bytes(),
                &mut row,
                None,
            );
            assert!(row.argument_scan_blocks(&target));
            assert!(row.argument_scan_blocks(&other));
            assert!(!row.unresolved_argument);
        }
        let mut row = HygieneInventory::default();
        let missing = other.join("missing/../artifact");
        record_argument(
            Path::new("/proc/self"),
            missing.as_os_str().as_bytes(),
            &mut row,
            None,
        );
        assert!(row.unresolved_argument);
        assert!(row.argument_scan_blocks(&target));
    }

    /// An artifact named only in a container argument protects its host-side output.
    #[test]
    fn hand_writer_argument_maps_a_foreign_bind_mount() {
        let temp = tempfile::tempdir().unwrap();
        let host = temp.path().canonicalize().unwrap();
        let target = host.join("target");
        fs::create_dir(&target).unwrap();
        let artifact = target.join("artifact");
        fs::write(&artifact, b"keep").unwrap();
        let dev = file_identity(&fs::metadata(&artifact).unwrap()).0;
        let mounts = (
            vec![Mount {
                dev,
                root: "/build/target".into(),
                point: "/container-output".into(),
            }],
            vec![Mount {
                dev,
                root: "/build".into(),
                point: host,
            }],
        );
        let mut row = HygieneInventory::default();
        for name in [
            b"/container-output/artifact".as_slice(),
            b"/container-output/future",
        ] {
            record_argument(Path::new("/proc/self"), name, &mut row, Some(&mounts));
        }
        assert!(row.references().next().is_none());
        assert!(row.argument_scan_blocks(&target));
        assert!(row
            .absolute_arguments
            .contains(artifact.as_os_str().as_bytes()));
        assert!(row
            .absolute_arguments
            .contains(target.join("future").as_os_str().as_bytes()));
        row.finish_argument_scan(std::slice::from_ref(&target))
            .unwrap();
        assert_eq!(
            row.absolute_arguments,
            [artifact.into_os_string().into_encoded_bytes()].into()
        );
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
