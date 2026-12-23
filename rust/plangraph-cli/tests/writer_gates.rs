//! A writer head fails its done gates by rule and path, and a clean head passes.
#![cfg(unix)]

use pg_worker_core::executable_test_support::write_ready_script;
use pg_worker_core::git_test_support::{command, configure};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const SOURCE: &str = "rust/sample/src/lib.rs";

/// A checkout with the real public scrub, one crate, a word list and a recording Cargo.
struct Fixture {
    directory: tempfile::TempDir,
    repo: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repo = directory.path().join("repo");
        let write = |path: &str, text: &str| {
            fs::create_dir_all(repo.join(path).parent().unwrap()).unwrap();
            fs::write(repo.join(path), text).unwrap();
        };
        let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/split");
        for name in [
            "make_public.py",
            "scrub_check.py",
            "manifest.toml",
            "scrub_ci.toml",
        ] {
            write(
                &format!("tools/split/{name}"),
                &fs::read_to_string(tools.join(name)).unwrap(),
            );
        }
        write("rust/Cargo.toml", "[workspace]\nmembers = ['sample']\n");
        write("rust/sample/Cargo.toml", "[package]\nname = 'sample'\n");
        write(SOURCE, "\n");
        // What marks a checkout as this repository.
        write("tools/hooks/pre-push", "");
        write("rust/pg-spawnd/Cargo.toml", "");
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["add", "."],
            &["commit", "-qm", "base"],
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        ] {
            assert!(command(&repo).args(args).status().unwrap().success());
        }
        let words = directory.path().join("config/plangraph/scrub-words.txt");
        fs::create_dir_all(words.parent().unwrap()).unwrap();
        fs::write(&words, "zebraquartz\n").unwrap();
        fs::set_permissions(&words, fs::Permissions::from_mode(0o600)).unwrap();
        fs::create_dir(directory.path().join("bin")).unwrap();
        write_ready_script(
            &directory.path().join("bin"),
            "cargo",
            r#"#!/bin/sh
printf '%s\n' "$*" >> "$CALLS"
source=sample/src/lib.rs
[ -f "$source" ] || source=rust/sample/src/lib.rs
case "$*" in
  fmt*) grep -q UNFORMATTED "$source" && { echo "Diff in $source:1"; exit 1; } ;;
  clippy*) grep -q LINT "$source" && { echo "error: $source:1"; exit 1; } ;;
  *ci_select::input_tests*)
    grep -q UNLISTED "$source" && { echo "$source:1: unlisted Rust input docs/x"; exit 1; } ;;
esac
echo 'test result: ok. 1 passed; 0 failed'
"#,
        );
        Self { directory, repo }
    }

    /// Commit the crate source and run the gates on that head.
    fn gates(&self, source: &str) -> Output {
        fs::write(self.repo.join(SOURCE), source).unwrap();
        assert!(command(&self.repo)
            .args(["commit", "-qam", "writer head", "--allow-empty"])
            .status()
            .unwrap()
            .success());
        self.run()
    }

    fn run(&self) -> Output {
        self.invoke(&self.repo, &[])
    }

    fn invoke(&self, cwd: &Path, leading: &[&std::ffi::OsStr]) -> Output {
        let path = std::env::join_paths(
            std::iter::once(self.directory.path().join("bin"))
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        configure(&mut child, cwd);
        child
            .env("PATH", path)
            .env("XDG_CONFIG_HOME", self.directory.path().join("config"))
            .env("CALLS", self.directory.path().join("calls"))
            .env_remove("PLANGRAPH_SCRUB_WORDS")
            .env_remove("PLANGRAPH_SCRUB_RULES")
            .env_remove("PREFLIGHT_PYTHON")
            .args(["ci", "writer-gates"])
            .args(leading)
            .args(["--base", "origin/main"])
            .output()
            .unwrap()
    }
}

/// Both streams of a run.
fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn a_clean_head_passes_every_gate_with_test_targets_linted() {
    let fixture = Fixture::new();
    let output = fixture.gates("pub fn clean() {}\n");
    assert!(output.status.success(), "{}", text(&output));
    let calls = fs::read_to_string(fixture.directory.path().join("calls")).unwrap();
    for expected in [
        "fmt --manifest-path rust/Cargo.toml -p sample -- --check",
        "clippy --manifest-path rust/Cargo.toml -p sample --all-targets -- -D warnings",
        "-p plangraph-cli --lib ci_select::input_tests",
        "-p pg-worker-core --test executable_fixtures",
    ] {
        assert!(calls.contains(expected), "{expected}: {calls}");
    }
}

#[test]
fn a_bad_head_fails_and_names_the_rule_and_the_path() {
    let fixture = Fixture::new();
    // Assembled here so this file itself passes the scrub.
    let home = format!("// /{}/{}/notes\n", "home", "quartzowner");
    for (source, gate, detail) in [
        ("// zebraquartz\n", "public-scrub", "private-word"),
        (home.as_str(), "public-scrub", "home-path"),
        ("// UNFORMATTED\n", "cargo-fmt", "Diff in"),
        ("// LINT\n", "clippy", "error:"),
        ("// UNLISTED\n", "repository-guards", "unlisted Rust input"),
    ] {
        let output = fixture.gates(source);
        let text = text(&output);
        assert!(!output.status.success(), "{source}: {text}");
        assert!(text.contains(&format!("writer gate {gate}:")), "{text}");
        assert!(text.contains(detail), "{detail}: {text}");
        assert!(text.contains("sample/src/lib.rs"), "{text}");
    }
}

#[test]
fn a_missing_word_list_fails_closed() {
    let fixture = Fixture::new();
    fs::remove_file(
        fixture
            .directory
            .path()
            .join("config/plangraph/scrub-words.txt"),
    )
    .unwrap();
    let output = fixture.gates("pub fn clean() {}\n");
    let text = text(&output);
    assert!(!output.status.success(), "{text}");
    assert!(
        text.contains("writer gate public-scrub:") && text.contains("word list is missing"),
        "{text}"
    );
}

#[test]
fn work_that_is_not_in_the_head_is_refused() {
    let fixture = Fixture::new();
    assert!(fixture.gates("pub fn clean() {}\n").status.success());
    fs::write(fixture.repo.join("rust/sample/src/forgotten.rs"), "").unwrap();
    let output = fixture.run();
    let text = text(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("forgotten.rs"), "{text}");
}

/// The hook names the pushed worktree and hands over its own Git variables.
#[test]
fn a_named_worktree_is_gated_and_a_head_with_nothing_to_gate_passes() {
    let fixture = Fixture::new();
    let elsewhere = tempfile::tempdir().unwrap();
    let named = [std::ffi::OsStr::new("--worktree"), fixture.repo.as_os_str()];
    let output = fixture.invoke(elsewhere.path(), &named);
    let report = text(&output);
    assert!(output.status.success(), "{report}");
    assert!(report.contains("origin/main already holds"), "{report}");
    assert!(!fixture.directory.path().join("calls").exists());
    fixture.gates("// LINT\n");
    let report = text(&fixture.invoke(elsewhere.path(), &named));
    assert!(report.contains("writer gate clippy:"), "{report}");
    let foreign = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q"][..],
        &["commit", "-qm", "base", "--allow-empty"],
    ] {
        assert!(command(foreign.path())
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let named = [
        std::ffi::OsStr::new("--worktree"),
        foreign.path().as_os_str(),
    ];
    let report = text(&fixture.invoke(elsewhere.path(), &named));
    assert!(report.contains("not a plangraph checkout"), "{report}");
}
