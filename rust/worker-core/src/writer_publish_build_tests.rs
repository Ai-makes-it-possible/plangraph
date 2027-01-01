use super::*;
use crate::executable_test_support::write_ready_executable;
use std::fs;

/// A Cargo that reports the binary `tool` of the folder; the n-th run (counted in a file) may
/// replace the executable first, as a concurrent build of another revision does, and says whether
/// the unit was fresh.
fn cargo(folder: &Path, script: &str) -> Command {
    let tool = folder.join("tool");
    fs::write(&tool, "A").unwrap();
    let report = r#"printf '%s\n' '{"reason":"compiler-artifact","target":{"name":"tool","kind":["bin"]},"executable":"'"$D"'/tool","fresh":'"$FRESH"'}'"#;
    let body = format!(
        "#!/bin/sh\n[ $# -eq 0 ] && exit 0\nD={d}\nN=$(cat $D/n 2>/dev/null || echo 0)\nN=$((N+1))\necho $N > $D/n\n{script}\n{report}\n",
        d = folder.display()
    );
    let path = folder.join("cargo");
    write_ready_executable(&path, body);
    Command::new(path)
}

fn staged(result: Result<tempfile::TempPath, String>) -> String {
    fs::read_to_string(result.unwrap()).unwrap()
}

/// A build that nobody disturbs is copied once and confirmed by one fresh run.
#[test]
fn an_undisturbed_build_is_staged_after_one_fresh_confirmation() {
    let folder = tempfile::tempdir().unwrap();
    let mut command = cargo(
        folder.path(),
        "FRESH=$([ $N -ge 2 ] && echo true || echo false)",
    );
    let copy = staged(build_bin(&mut command, folder.path(), "m", "tool", None));
    assert_eq!(copy, "A");
    assert_eq!(
        fs::read_to_string(folder.path().join("n")).unwrap().trim(),
        "2"
    );
}

/// Another revision replaces the output between the build and the copy: the confirming run
/// rebuilds (not fresh), so the copy is taken again from the rebuilt output.
#[test]
fn an_output_replaced_before_the_copy_is_never_kept() {
    let folder = tempfile::tempdir().unwrap();
    let script = "case $N in 1) printf B > $D/tool; FRESH=false;; 2) printf A > $D/tool; FRESH=false;; *) FRESH=true;; esac";
    let mut command = cargo(folder.path(), script);
    // Run 1 builds "A" then another build leaves "B" (run 1 wrote B after Cargo's report);
    // run 2 is the confirming run and rebuilds "A"; runs 3 and 4 confirm the second copy.
    let copy = staged(build_bin(&mut command, folder.path(), "m", "tool", None));
    assert_eq!(copy, "A");
    assert_eq!(
        fs::read_to_string(folder.path().join("n")).unwrap().trim(),
        "4"
    );
}

/// A target that keeps changing is an error, not a copy of an unknown revision.
#[test]
fn a_target_that_never_settles_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut command = cargo(folder.path(), "FRESH=false");
    let error = build_bin(&mut command, folder.path(), "m", "tool", None).unwrap_err();
    assert!(error.contains("changed under the build 3 times"), "{error}");
}
