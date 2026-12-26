/// The last probe folder a listing with time to spare finds under `root`.
fn list(root: &Path) -> ProbeFolder {
    let end = Instant::now() + Duration::from_secs(20);
    probes::folders(root, end).unwrap().pop().unwrap()
}

fn real_folder() -> (tempfile::TempDir, ProbeFolder, Linux) {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let state = base.join("state");
    std::fs::create_dir(base.join("plangraph-leg-probe-real")).unwrap();
    record_io::ensure_private_dir(&state).unwrap();
    let backend = Linux {
        state,
        host: "fixture".into(),
    };
    let folder = list(&base);
    (root, folder, backend)
}

fn remove(backend: &Linux, folder: &ProbeFolder) -> io::Result<()> {
    backend.remove_folder(folder, Instant::now() + Duration::from_secs(20))
}

#[test]
fn the_real_removal_refuses_a_folder_a_process_works_in_or_holds_open() {
    let (_root, folder, backend) = real_folder();
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(&folder.path)
        .spawn()
        .unwrap();
    let refused = remove(&backend, &folder);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(refused.is_err() && folder.path.is_dir());

    // A file held open counts, although no process works in the folder.
    let held = folder.path.join("log");
    std::fs::write(&held, "").unwrap();
    let folder = list(folder.path.parent().unwrap());
    let open = std::fs::File::open(&held).unwrap();
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(refused.to_string(), "a process uses the folder");
    drop(open);

    remove(&backend, &folder).unwrap();
    assert!(!folder.path.exists());
    let journal = std::fs::read_to_string(backend.state.join("cleanup.ndjson")).unwrap();
    assert!(journal.contains("leg-probe-folder"), "{journal}");
}

#[test]
fn the_real_removal_refuses_a_nested_protected_project() {
    let (_root, folder, backend) = real_folder();
    std::fs::create_dir_all(folder.path.join("output/basic-analysis")).unwrap();
    let folder = list(folder.path.parent().unwrap());
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    assert!(folder.path.join("output/basic-analysis").is_dir());
}

/// A bare clone under a neutral name is known by its origin.
#[test]
fn the_real_removal_refuses_a_nested_bare_repository_of_a_protected_project() {
    let (_root, folder, backend) = real_folder();
    let bare = folder.path.join("output/mirror");
    std::fs::create_dir_all(&bare).unwrap();
    crate::git::git(&bare, &["init", "--bare", "--quiet"]).unwrap();
    let origin = [
        "config",
        "remote.origin.url",
        "/elsewhere/basic-analysis.git",
    ];
    crate::git::git(&bare, &origin).unwrap();
    let folder = list(folder.path.parent().unwrap());
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    assert!(bare.join("HEAD").is_file());
}

#[test]
fn the_real_removal_refuses_another_or_a_changed_folder_under_the_listed_name() {
    let (_root, folder, backend) = real_folder();
    let base = folder.path.parent().unwrap().to_owned();
    // The listed folder lives on elsewhere, so the replacement cannot take its inode.
    std::fs::rename(&folder.path, folder.path.with_file_name("moved")).unwrap();
    std::fs::create_dir(&folder.path).unwrap();
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "the folder changed since it was listed"
    );

    // Output written into an existing subfolder leaves the folder's own time as it was.
    std::fs::create_dir(folder.path.join("output")).unwrap();
    let folder = list(&base);
    let own = folder.path.metadata().unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(folder.path.join("output/late"), "").unwrap();
    assert_eq!(folder.path.metadata().unwrap().modified().unwrap(), own);
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "the folder changed since it was listed"
    );
    assert!(folder.path.join("output/late").is_file());
    // A new listing counts that write as the latest change of the folder.
    assert!(list(&base).changed > folder.changed);
}

fn set_time(path: &Path, time: std::time::SystemTime) {
    std::fs::File::open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn modified(path: &Path) -> std::time::SystemTime {
    path.metadata().unwrap().modified().unwrap()
}

/// A rewrite in place that puts the old time back, as a copy that keeps times does.
#[test]
fn the_real_removal_refuses_an_overwrite_that_keeps_the_old_time() {
    let (_root, folder, backend) = real_folder();
    let base = folder.path.parent().unwrap().to_owned();
    let output = folder.path.join("output");
    std::fs::write(&output, "listed").unwrap();
    let folder = list(&base);
    let old = modified(&output);
    // The change time comes from a clock of a few milliseconds' grain.
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(&output, "edited").unwrap();
    set_time(&output, old);
    // The newest time in the tree is still the listed one.
    assert_eq!(list(&base).changed, folder.changed);
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "the folder changed since it was listed"
    );
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "edited");
}

/// Another file of the same size under the name, with the old times on it and on its folder.
#[test]
fn a_replaced_file_that_kept_the_old_times_changes_the_listed_folder() {
    let (_root, folder, _backend) = real_folder();
    let base = folder.path.parent().unwrap().to_owned();
    let output = folder.path.join("output");
    std::fs::write(&output, "listed").unwrap();
    let folder = list(&base);
    let (old, own) = (modified(&output), modified(&folder.path));
    let fresh = folder.path.join("fresh");
    std::fs::write(&fresh, "edited").unwrap();
    set_time(&fresh, old);
    std::fs::rename(&fresh, &output).unwrap();
    set_time(&folder.path, own);
    assert_eq!(list(&base).changed, folder.changed);
    assert!(!folder.unchanged(Instant::now() + Duration::from_secs(20)));
}

/// Another directory takes the name between the folder's first reading and the scan of its tree.
#[test]
fn a_directory_swapped_in_before_the_scan_is_not_listed() {
    let (_root, folder, _backend) = real_folder();
    let first = folder.path.symlink_metadata().unwrap();
    // The first one lives on elsewhere, so the replacement cannot take its inode.
    std::fs::rename(&folder.path, folder.path.with_file_name("moved")).unwrap();
    std::fs::create_dir(&folder.path).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    let listed = ProbeFolder::listed(folder.path.clone(), &first, false, end);
    assert!(listed.is_none(), "{listed:?}");
}
