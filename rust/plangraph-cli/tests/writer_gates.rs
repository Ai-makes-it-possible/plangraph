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
        write("rust/sample/src/other.rs", "\n");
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
[ -z "${GIT_DIR+x}${GIT_INDEX_FILE+x}" ] || { echo "inherited Git variables"; exit 1; }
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
        self.invoke(&self.repo, &[], &[])
    }

    fn invoke(&self, cwd: &Path, leading: &[&str], env: &[(&str, &Path)]) -> Output {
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
            .env_remove("PLANGRAPH_WRITER_GATES_REMOTE")
            .env_remove("PREFLIGHT_PYTHON")
            .envs(env.iter().copied())
            .args(["ci", "writer-gates"])
            .args(leading)
            .args(["--base", "origin/main"])
            .output()
            .unwrap()
    }

    fn remove_words(&self) {
        let words = self
            .directory
            .path()
            .join("config/plangraph/scrub-words.txt");
        fs::remove_file(words).unwrap();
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
        // Neither the failed command nor the place of the word list.
        assert!(!text.contains("--words"), "{text}");
        assert!(!text.contains("config/plangraph"), "{text}");
    }
}

#[test]
fn a_missing_word_list_refuses_unless_the_named_remote_is_private() {
    let fixture = Fixture::new();
    fixture.remove_words();
    assert!(command(&fixture.repo)
        .args(["config", "remote.hidden.plangraph-private", "true"])
        .status()
        .unwrap()
        .success());
    let output = fixture.gates("pub fn clean() {}\n");
    let report = text(&output);
    assert!(!output.status.success(), "{report}");
    assert!(
        report.contains("writer gate public-scrub:") && report.contains("word list is missing"),
        "{report}"
    );
    let toward = |remote: &str| {
        let env = [("PLANGRAPH_WRITER_GATES_REMOTE", Path::new(remote))];
        fixture.invoke(&fixture.repo, &[], &env)
    };
    for (remote, passes) in [("hidden", true), ("origin", false)] {
        let output = toward(remote);
        assert_eq!(output.status.success(), passes, "{}", text(&output));
    }
    // A private remote goes without the private words, never without the public rules.
    // Assembled here so this file itself passes the scrub.
    fixture.gates(&format!("// /{}/{}/notes\n", "home", "quartzowner"));
    let report = text(&toward("hidden"));
    assert!(report.contains("home-path"), "{report}");
    assert!(report.contains("writer gates: 3/4 passed"), "{report}");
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

/// The top level is found first; relative site rules belong to the caller's folder.
/// A push hook installed from an earlier head names the checkout with `--worktree`.
#[test]
fn a_run_from_a_subdirectory_gates_the_whole_checkout() {
    let fixture = Fixture::new();
    let below = fixture.repo.join("rust/sample");
    let rules = [("PLANGRAPH_SCRUB_RULES", Path::new("../../../rules.toml"))];
    fs::write(
        fixture.directory.path().join("rules.toml"),
        "[scrub]\nhostname_patterns = ['quartzbox']\n",
    )
    .unwrap();
    assert!(fixture.gates("// LINT quartzbox\n").status.code() == Some(1));
    let outside = fixture.directory.path();
    let named = ["--worktree", fixture.repo.to_str().unwrap()];
    for output in [
        fixture.invoke(&below, &[], &rules),
        fixture.invoke(
            outside,
            &named,
            &[("PLANGRAPH_SCRUB_RULES", Path::new("rules.toml"))],
        ),
    ] {
        let report = text(&output);
        assert!(report.contains("hostname"), "{report}");
        assert!(report.contains("writer gate clippy:"), "{report}");
        assert!(report.contains("writer gates: 2/4 passed"), "{report}");
    }
}

#[test]
fn a_shared_ci_input_lints_the_workspace() {
    let fixture = Fixture::new();
    let action = fixture.repo.join(".github/actions/bounded-step/action.yml");
    fs::create_dir_all(action.parent().unwrap()).unwrap();
    fs::write(action, "name: bounded\n").unwrap();
    assert!(command(&fixture.repo)
        .args(["add", "."])
        .status()
        .unwrap()
        .success());
    let output = fixture.gates("\n");
    assert!(output.status.success(), "{}", text(&output));
    let calls = fs::read_to_string(fixture.directory.path().join("calls")).unwrap();
    let lint = "clippy --manifest-path rust/Cargo.toml -p sample --all-targets -- -D warnings";
    assert!(calls.contains(lint), "{calls}");
}

#[test]
fn a_change_under_a_non_ascii_path_is_linted() {
    let fixture = Fixture::new();
    fs::write(fixture.repo.join("rust/sample/src/\u{e9}t\u{e9}.rs"), "").unwrap();
    assert!(command(&fixture.repo)
        .args(["add", "."])
        .status()
        .unwrap()
        .success());
    let output = fixture.gates("\n");
    assert!(output.status.success(), "{}", text(&output));
    let calls = fs::read_to_string(fixture.directory.path().join("calls")).unwrap();
    assert!(calls.contains("clippy --manifest-path"), "{calls}");
}

#[test]
fn inherited_git_variables_do_not_reach_the_gates() {
    let fixture = Fixture::new();
    assert!(fixture.gates("pub fn clean() {}\n").status.success());
    let elsewhere = fixture.directory.path().join("elsewhere");
    let index = elsewhere.join("index");
    let env = [
        ("GIT_DIR", elsewhere.as_path()),
        ("GIT_INDEX_FILE", index.as_path()),
    ];
    let output = fixture.invoke(&fixture.repo, &[], &env);
    assert!(output.status.success(), "{}", text(&output));
}

#[test]
fn a_head_with_nothing_to_gate_passes() {
    let fixture = Fixture::new();
    let report = text(&fixture.run());
    assert!(report.contains("origin/main already holds"), "{report}");
    assert!(!fixture.directory.path().join("calls").exists());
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
    let report = text(&fixture.invoke(foreign.path(), &[], &[]));
    assert!(report.contains("not a plangraph checkout"), "{report}");
}
