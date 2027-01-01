//! Collect argument-only references to an original Cargo path after rename.
use super::*;
use std::os::unix::fs::symlink;

/// A real cmdline path collected after parking survives the version 2 scope filter.
#[test]
fn scheduled_arguments_keep_vacated_cargo_output() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let writers = base.join("writers");
    let clone = writers.join("writer");
    let original = clone.join("target");
    fs::create_dir_all(original.join("debug")).unwrap();
    let artifact = original.join("debug/artifact");
    fs::write(&artifact, b"keep").unwrap();
    fs::rename(&original, clone.join("parked")).unwrap();
    let alias = base.join("bind-alias");
    let alias_artifact = alias.join("debug/artifact");
    let dev = file_identity(&clone.metadata().unwrap()).0;
    let mounts = vec![
        Mount {
            dev,
            root: "/".into(),
            point: "/".into(),
        },
        Mount {
            dev,
            root: original.clone(),
            point: alias,
        },
    ];
    let mounts = (mounts.clone(), mounts);

    let pid = base.join("process");
    fs::create_dir(&pid).unwrap();
    symlink("/", pid.join("root")).unwrap();
    symlink(&clone, pid.join("cwd")).unwrap();
    for arg in [
        b"target/debug/artifact".as_slice(),
        artifact.as_os_str().as_bytes(),
        alias_artifact.as_os_str().as_bytes(),
    ] {
        let mut row = HygieneInventory::default();
        record_argument(&pid, arg, &mut row, Some(&mounts));
        row.finish_argument_scan(&[writers.clone(), original.clone()])
            .unwrap();
        assert_eq!(
            row.absolute_arguments,
            [artifact.as_os_str().as_bytes().to_vec()].into()
        );
        assert!(row.argument_scan_blocks(&original));
    }
}
