use super::{Probe, Runner};

/// The real probe command must commit in an independent, packed local clone.
#[cfg(unix)]
#[test]
fn workspace_write_probe_commits_in_an_independent_packed_clone() {
    use pg_worker_core::host_readiness::Native;
    use std::os::unix::fs::MetadataExt;

    let temp = tempfile::tempdir().unwrap();
    let codex = temp.path().join("codex");
    pg_worker_core::executable_test_support::write_private_executable(
        &codex,
        r#"#!/bin/sh
set -eu
fixture=${0%/*}
case "$PWD" in
    */worktree) ;;
    */clone)
        case "$7" in
            sandbox_workspace_write.writable_roots=*'/clone/.git"'*) ;;
            *) exit 3 ;;
        esac
        if [ -f "$fixture/deny-clone" ]; then
            mv .git/objects/pack .git/objects/hidden-packs
            touch "$fixture/hidden-packs"
        fi
        ;;
    *) exit 2 ;;
esac
shift 7
[ "$1" = -- ]
shift
"$@"
if [ "${PWD##*/}" = clone ]; then
    test -f ready.txt
    test ! -e .git/objects/info/alternates
    set -- .git/objects/pack/*.idx
    test "$#" = 1
    test "$(stat -c %h "$1")" = 1
    mkdir "$fixture/captured-clone"
    cp -a . "$fixture/captured-clone"
fi
"#,
    );
    let mut runner = Native {
        project: temp.path().to_owned(),
        codex,
        executable: env!("CARGO_BIN_EXE_pg-host-readiness").into(),
        tool_path: None,
    };
    let scratch = temp.path().join("pass");
    std::fs::create_dir(&scratch).unwrap();
    runner
        .probe(Probe::Commit, &scratch, "workspace-write")
        .unwrap();
    let clone = temp.path().join("captured-clone");
    assert!(clone.join("ready.txt").is_file());
    assert!(!clone.join(".git/objects/info/alternates").exists());
    let indexes: Vec<_> = std::fs::read_dir(clone.join(".git/objects/pack"))
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "idx"))
        .collect();
    assert_eq!(indexes.len(), 1);
    assert_eq!(indexes[0].metadata().unwrap().nlink(), 1);
    let writer = temp.path().join("writer");
    let status = std::process::Command::new(&runner.executable)
        .arg("--clone-writer")
        .arg(&clone)
        .arg(&writer)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(writer.join("ready.txt").is_file());
    assert!(!writer.join(".git/objects/info/alternates").exists());

    let scratch = temp.path().join("refuse");
    std::fs::create_dir(&scratch).unwrap();
    std::fs::write(temp.path().join("deny-clone"), "").unwrap();
    assert!(runner
        .probe(Probe::Commit, &scratch, "workspace-write")
        .is_err());
    assert!(temp.path().join("hidden-packs").is_file());
}
