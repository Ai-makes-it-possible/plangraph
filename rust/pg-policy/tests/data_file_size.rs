//! `pg-policy --check-data-file-size` holds a data repository's `router/` files to 800 lines.

use pg_worker_core::git_test_support;
use std::path::Path;
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(root).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Write `files` (`None` removes one), commit and return the revision.
fn commit(root: &Path, files: &[(&str, Option<String>)]) -> String {
    for (path, content) in files {
        let path = root.join(path);
        match content {
            Some(content) => {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, content).unwrap();
            }
            None => std::fs::remove_file(path).unwrap(),
        }
    }
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "step", "--allow-empty"]);
    git(root, &["rev-parse", "HEAD"])
}

fn lines(count: usize) -> Option<String> {
    Some("x\n".repeat(count))
}

fn check(root: &Path, base: &str, head: &str) -> (bool, String) {
    let elsewhere = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
        .current_dir(elsewhere.path())
        .arg("--check-data-file-size")
        .arg("--repo")
        .arg(root)
        .args(["--base", base, "--head", head])
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

fn assert_refused(root: &Path, base: &str, head: &str, expected: &str) {
    let (passed, output) = check(root, base, head);
    assert!(
        !passed && output.contains(expected),
        "{expected:?}: {output}"
    );
}

#[test]
fn data_file_size_uses_pin_and_rejects_new_over_cap_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let base = commit(root, &[("router/a.py", lines(800))]);
    let kept = commit(
        root,
        &[
            ("outside.py", lines(900)),
            ("router/blob.bin", Some("\0\n".repeat(900))),
        ],
    );
    std::fs::write(root.join("router/a.py"), "x\n".repeat(900)).unwrap();
    let (passed, output) = check(root, &base, &kept);
    assert!(passed, "{output}");

    for path in [
        "router/a.py",
        "router/vendor/v.json",
        "router/c.lock",
        "router/d.svg",
    ] {
        let head = commit(root, &[(path, lines(801))]);
        assert_refused(root, &base, &head, &format!("{path}: 801 lines"));
    }
    let (passed, output) = check(root, "no-such-rev", &base);
    assert!(!passed && !output.is_empty(), "{output}");
}

#[test]
fn data_file_size_baseline_is_shrink_only_and_drops_resolved_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let old = commit(
        root,
        &[("router/big.py", lines(900)), ("router/two.py", lines(850))],
    );
    let entry = |big: usize| {
        Some(format!(
            "# over the cap\nrouter/big.py {big}\nrouter/two.py 850\n"
        ))
    };
    // Without a baseline the over-cap files are unrecorded; the first one records them.
    assert_refused(root, &old, &old, "router/big.py: record its 900 lines");
    let base = commit(root, &[(".filesize-baseline", entry(900))]);
    let (passed, output) = check(root, &old, &base);
    assert!(passed, "{output}");

    let shrunk = commit(
        root,
        &[
            ("router/big.py", lines(880)),
            (".filesize-baseline", entry(880)),
        ],
    );
    let (passed, output) = check(root, &base, &shrunk);
    assert!(passed, "{output}");

    for (big, recorded, expected) in [
        (901, entry(901), "grew past its baseline 900"),
        (880, entry(900), "record its 880 lines"),
        (900, Some("router/two.py 850\n".into()), "record its 900"),
        (800, entry(800), "router/big.py: remove its entry"),
        (900, Some("router/big.py\n".into()), "malformed line"),
        (900, Some("other 900\n".into()), "not a file under router/"),
    ] {
        git(root, &["reset", "-q", "--hard", &base]);
        let head = commit(
            root,
            &[
                ("router/big.py", lines(big)),
                (".filesize-baseline", recorded),
            ],
        );
        assert_refused(root, &base, &head, expected);
    }

    git(root, &["reset", "-q", "--hard", &base]);
    let renamed = commit(
        root,
        &[
            ("router/big.py", None),
            ("router/new.py", lines(900)),
            (
                ".filesize-baseline",
                Some("router/new.py 900\nrouter/two.py 850\n".into()),
            ),
        ],
    );
    assert_refused(root, &base, &renamed, "router/new.py: 900 lines is above");
    assert_refused(
        root,
        &base,
        &renamed,
        "router/new.py: .filesize-baseline may not gain",
    );

    git(root, &["reset", "-q", "--hard", &base]);
    let stale = commit(root, &[("router/big.py", None)]);
    assert_refused(root, &base, &stale, "router/big.py: remove its entry");
}
