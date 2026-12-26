//! The installed native `handoff-check` needs no data checkout and replaces the legacy link.
use super::{make_exec, run_bin, stdout};
use std::{fs, os::unix::fs::symlink, path::Path};

#[test]
fn checker_is_native_without_router_checkout() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let installed = home.join(".local/bin");
    let earlier = root.path().join("earlier");
    let native = installed.join("handoff-check");
    let legacy = root.path().join("old-data/router/bin/handoff-check");
    make_exec(&native);
    make_exec(&legacy);
    for tool in ["resume-digest", "fleet-name"] {
        make_exec(&installed.join(tool));
    }
    fs::create_dir_all(&earlier).unwrap();
    let path = std::env::join_paths([&earlier, &installed]).unwrap();
    let gone = root.path().join("no-data");
    let sync = || {
        let out = run_bin(
            env!("CARGO_BIN_EXE_host-sync"),
            &home,
            Path::new(&path),
            &[("PG_DATA_DIR", &gone)],
            &[],
        );
        (out.status.code(), stdout(&out))
    };

    let (code, text) = sync();
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains(&format!("OK handoff-check: {}", native.display())));

    let link = earlier.join("handoff-check");
    symlink(&legacy, &link).unwrap();
    let (code, text) = sync();
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("LINKED handoff-check:"), "{text}");
    assert_eq!(fs::read_link(&link).unwrap(), native);

    fs::remove_file(&link).unwrap();
    make_exec(&link);
    let (code, text) = sync();
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL handoff-check:"), "{text}");
    assert!(!fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());

    // The other tools keep their own diagnosis.
    fs::remove_file(&link).unwrap();
    fs::remove_file(installed.join("fleet-name")).unwrap();
    let (code, text) = sync();
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("OK handoff-check:"), "{text}");
    assert!(text.contains("OK resume-digest:"), "{text}");
    assert!(
        text.contains("FAIL fleet-name: missing from PATH;"),
        "{text}"
    );
}
