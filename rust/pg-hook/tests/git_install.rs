#![cfg(unix)]
#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

use std::path::Path;
use std::process::{Command, Output};

/// The managed shim preserves the Git remote and stdin and propagates the legacy result.
#[test]
fn writer_provenance_managed_hook_forwards_git_remote() {
    use pg_worker_core::executable_test_support::write_ready_executable;
    use std::fs;
    let fixture = tempfile::tempdir().unwrap();
    let root = &fixture.path().join("main");
    fs::create_dir(root).unwrap();
    let linked = &fixture.path().join("linked");
    let remote = &fixture.path().join("remote.git");
    assert!(git(root, &["init", "-b", "main"]).status.success());
    fs_setup_managed_hook_fixture(root);
    assert!(git(root, &["add", "tools"]).status.success());
    let base = git(root, &["commit", "-m", "fixture"]);
    assert!(base.status.success(), "{base:?}");
    assert!(git(
        root,
        &["worktree", "add", "-b", "linked", linked.to_str().unwrap()]
    )
    .status
    .success());
    fs::create_dir(remote).unwrap();
    assert!(git(remote, &["init", "--bare"]).status.success());
    assert!(git(
        linked,
        &["remote", "add", "fixture-remote", remote.to_str().unwrap()]
    )
    .status
    .success());
    let custom = fixture.path().join("custom");
    fs::create_dir(&custom).unwrap();
    write_ready_executable(
        custom.join("commit-msg"),
        b"#!/bin/sh\nprintf '%s\\n' 'custom commit ran' >&2\n",
    );
    write_ready_executable(custom.join("pre-push"), b"#!/bin/sh\ndd if=/dev/zero bs=1024 count=1025 2>/dev/null\nprintf '%s\\n' 'custom push ran'\n");
    assert!(git(root, &["config", "extensions.worktreeConfig", "true"])
        .status
        .success());
    let sibling = fixture.path().join("sibling-hooks");
    fs::create_dir(&sibling).unwrap();
    write_ready_executable(
        sibling.join("commit-msg"),
        b"#!/bin/sh\nprintf '%s\\n' 'sibling commit ran' >&2\n",
    );
    assert!(git(
        root,
        &[
            "config",
            "--worktree",
            "core.hooksPath",
            sibling.to_str().unwrap()
        ]
    )
    .status
    .success());
    let sibling_config = git(root, &["rev-parse", "--git-path", "hooks"]);
    assert!(git(
        linked,
        &[
            "config",
            "--worktree",
            "core.hooksPath",
            custom.to_str().unwrap()
        ]
    )
    .status
    .success());
    let output = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
        .arg("--install-managed")
        .arg(linked)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    pg_worker_core::writer_publish::verify_managed_hooks(linked).unwrap();
    assert_eq!(
        git(root, &["rev-parse", "--git-path", "hooks"]).stdout,
        sibling_config.stdout
    );
    let sibling_commit = git(root, &["commit", "--allow-empty", "-m", "sibling"]);
    assert!(
        sibling_commit.status.success()
            && String::from_utf8_lossy(&sibling_commit.stderr).contains("sibling commit ran"),
        "{sibling_commit:?}"
    );
    let committed = git(
        linked,
        &["commit", "--allow-empty", "-m", "linked\n\nWriter: fixture"],
    );
    assert!(
        committed.status.success()
            && String::from_utf8_lossy(&committed.stderr).contains("custom commit ran"),
        "{committed:?}"
    );
    let head = git(linked, &["rev-parse", "HEAD"]);
    let head = String::from_utf8(head.stdout).unwrap();
    let output = pg_worker_core::git_test_support::command(linked)
        .args(["push", "fixture-remote", "HEAD:refs/tags/fixture"])
        .env("PLANGRAPH_MANAGED_PUSH_REMOTE", "inherited")
        .env("PLANGRAPH_MANAGED_PUSH_POLICY", "inherited")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let payload_len = 1024 * 1025;
    assert!(output.stdout.len() > payload_len, "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout[payload_len..]);
    assert!(stdout.contains("custom push ran"));
    assert!(stdout.contains(&format!(
        "fixture-remote {} fixture-remote \n",
        remote.display()
    )));
    assert!(stdout.contains(&format!(
        "HEAD {} refs/tags/fixture {}",
        head.trim(),
        "0".repeat(40)
    )));
    assert!(
        !git(remote, &["rev-parse", "--verify", "refs/tags/fixture"])
            .status
            .success()
    );
}

/// A cold managed push prepares once before invoking the legacy delegate for all refs.
#[test]
fn writer_provenance_managed_hook_prepares_policy_before_delegation() {
    use std::{fs, io::Write, process::Stdio};

    if let Some(target) = std::env::var_os("PG_FIXTURE_BUILD_TARGET") {
        #[cfg(target_os = "linux")]
        assert!(
            pg_worker_core::cargo_cache::try_exclusive_lease(Path::new(&target))
                .unwrap()
                .is_none()
        );
        let _ = target;
        return;
    }
    if let Some(target) = std::env::var_os("PG_FIXTURE_DELEGATE_TARGET") {
        let record = std::env::var_os(pg_hook::pre_push::MANAGED_POLICY).unwrap();
        let policy: serde_json::Value = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
        assert!(Path::new(policy["executable"].as_str().unwrap()).is_file());
        let checkout = Path::new(policy["checkout"].as_str().unwrap());
        assert_ne!(checkout, std::env::current_dir().unwrap());
        assert_eq!(
            checkout.join("tools/hooks/pre-push"),
            Path::new(&std::env::var_os("PG_FIXTURE_HOOK").unwrap())
        );
        let origin = git(checkout, &["remote", "get-url", "origin"]);
        assert!(origin.status.success(), "{origin:?}");
        assert_eq!(
            Path::new(String::from_utf8_lossy(&origin.stdout).trim())
                .canonicalize()
                .unwrap(),
            Path::new(&std::env::var_os("PG_FIXTURE_ORIGIN").unwrap())
                .canonicalize()
                .unwrap()
        );
        assert!(git(
            checkout,
            &[
                "fetch",
                "--quiet",
                "origin",
                "refs/heads/main:refs/remotes/origin/main"
            ]
        )
        .status
        .success());
        // Replay must be able to take the target exclusively while it uses the private policy.
        #[cfg(target_os = "linux")]
        let _replay = pg_worker_core::cargo_cache::try_exclusive_lease(Path::new(&target))
            .unwrap()
            .expect("staging must release the build lease before delegation");
        let _ = target;
        let event_file = std::env::var_os("PG_FIXTURE_EVENTS").unwrap();
        let before = fs::read(&event_file).unwrap();
        let input = fs::read_to_string(std::env::var_os("PG_FIXTURE_UPDATES").unwrap()).unwrap();
        let alternate = std::env::var("PG_FIXTURE_STALE_BASE").unwrap();
        let expected = i32::from(!alternate.is_empty());
        let base = if alternate.is_empty() {
            policy["base"].as_str().unwrap()
        } else {
            &alternate
        };
        for row in input.lines() {
            let fields: Vec<_> = row.split_whitespace().collect();
            assert_eq!(
                pg_hook::pre_push::run(&[
                    fields[2].into(),
                    fields[3].into(),
                    base.into(),
                    fields[1].into()
                ]),
                expected
            );
        }
        assert_eq!(fs::read(event_file).unwrap(), before);
        return;
    }

    let fixture = tempfile::tempdir().unwrap();
    let physical_root = fixture.path().join("repo");
    fs::create_dir(&physical_root).unwrap();
    let root = fixture.path().join("repo-link");
    std::os::unix::fs::symlink(&physical_root, &root).unwrap();
    assert!(git(&root, &["init", "-b", "main"]).status.success());
    fs_setup_managed_hook_fixture(&root);
    for name in [
        "rust/pg-policy/Cargo.toml",
        "tools/ci_commit_exempt.txt",
        "tools/check_new_code_lang.py",
        "tools/split/scrub_check.py",
        "tools/split/manifest.toml",
        "tools/split/scrub_ci.toml",
    ] {
        let file = root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, []).unwrap();
    }
    assert!(git(&root, &["add", "."]).status.success());
    assert!(git(&root, &["commit", "-qm", "base"]).status.success());
    let upstream = fixture.path().join("upstream.git");
    fs::create_dir(&upstream).unwrap();
    assert!(git(&upstream, &["init", "--bare", "-b", "main"])
        .status
        .success());
    assert!(git(&root, &["remote", "add", "origin", "../upstream.git"])
        .status
        .success());
    assert!(
        git(&root, &["push", "-q", "origin", "HEAD:refs/heads/main"])
            .status
            .success()
    );
    assert!(git(&root, &["checkout", "--detach"]).status.success());
    assert!(git(&root, &["branch", "-D", "main"]).status.success());
    let head = String::from_utf8(git(&root, &["rev-parse", "HEAD"]).stdout).unwrap();
    assert!(git(
        &root,
        &["update-ref", "refs/remotes/origin/main", head.trim()]
    )
    .status
    .success());
    let installed = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
        .arg("--install-managed")
        .arg(&root)
        .output()
        .unwrap();
    assert!(installed.status.success(), "{installed:?}");
    let hook = String::from_utf8(
        git(
            &root,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "hooks/pre-push",
            ],
        )
        .stdout,
    )
    .unwrap();
    let cargo_home = fixture.path().join("cargo-home");
    let tools = cargo_home.join("bin");
    fs::create_dir_all(&tools).unwrap();
    let shadow = fixture.path().join("shadow");
    fs::create_dir(&shadow).unwrap();
    let write = |path, body: &[u8]| {
        pg_worker_core::executable_test_support::write_ready_executable(path, body);
    };
    for program in ["cargo", "plangraph"] {
        pg_worker_core::executable_test_support::write_executable(
            shadow.join(program),
            b"#!/bin/sh\nexit 91\n",
        );
    }
    write(
        tools.join("plangraph"),
        format!(
            "#!/bin/sh\nprintf '%s\\n' '{}'\n",
            pg_worker_core::writer_publish::PREVIOUS_MANAGED_HOOK_VERSION
        )
        .as_bytes(),
    );
    write(
        tools.join("cargo"),
        br#"#!/bin/sh
set -eu
[ "$CARGO_BUILD_BUILD_DIR" = "$CARGO_TARGET_DIR" ]
[ "${CARGO_TARGET_DIR%/*}" = "${PG_FIXTURE_TARGET%/*}/writer-publication-programs" ]
case "${CARGO_TARGET_DIR##*/}" in .build-*) ;; *) exit 1 ;; esac
# Physically too, it lies outside the leased target, whatever links its parents hold.
# The cache root is a real folder beside the leased target, and the build folder is its direct child.
[ ! -L "${CARGO_TARGET_DIR%/*}" ] || exit 1
[ "$(cd "$CARGO_TARGET_DIR" && pwd -P)" = "$(cd "${PG_FIXTURE_TARGET%/*}" && pwd -P)/writer-publication-programs/${CARGO_TARGET_DIR##*/}" ] || exit 1
case "$(ls -ld "$CARGO_TARGET_DIR")" in drwx------*) ;; *) exit 1 ;; esac
if [ -f "$PG_FIXTURE_DIRS" ] && grep -qxF "$CARGO_TARGET_DIR" "$PG_FIXTURE_DIRS"; then exit 1; fi
printf '%s\n' "$CARGO_TARGET_DIR" >> "$PG_FIXTURE_DIRS"
[ "$PWD" != "$PG_FIXTURE_REPO" ]
PG_FIXTURE_BUILD_TARGET="$PG_FIXTURE_TARGET" \
    "$PG_FIXTURE_TEST" --exact writer_provenance_managed_hook_prepares_policy_before_delegation --nocapture >&2
printf 'build\n' >> "$PG_FIXTURE_EVENTS"
[ "${PG_FIXTURE_FAIL_BUILD:-0}" = 0 ]
printf '{"reason":"compiler-artifact","target":{"name":"pg-policy","kind":["bin"]},"executable":"%s"}\n' "$PG_FIXTURE_POLICY"
"#,
    );
    write(
        tools.join("delegate"),
        br#"#!/bin/sh
set -eu
[ "${4##*/}" = pre-push ]
[ "$PLANGRAPH_MANAGED_PUSH_REMOTE" = fixture-remote ]
printf 'delegate\n' >> "$PG_FIXTURE_EVENTS"
cat > "$PG_FIXTURE_UPDATES"
PG_FIXTURE_HOOK="$4" PG_FIXTURE_DELEGATE_TARGET="$PG_FIXTURE_TARGET" PREFLIGHT_PYTHON="$PG_FIXTURE_PYTHON" \
    exec "$PG_FIXTURE_TEST" --exact writer_provenance_managed_hook_prepares_policy_before_delegation --nocapture
"#,
    );
    write(tools.join("gh"), b"#!/bin/sh\nprintf '[]\\n'\n");
    let input = ["lane/one", "batch-two"]
        .map(|name| {
            format!(
                "HEAD {} refs/heads/{name} {}\n",
                head.trim(),
                "0".repeat(40)
            )
        })
        .concat();
    let target = fixture.path().join("target");
    let events = fixture.path().join("events");
    let build_dirs = fixture.path().join("build-dirs");
    let updates = fixture.path().join("updates");
    let python = test_python::command().get_program().to_owned();
    let run = |fail_build: bool, input: &str, stale_base: &str| {
        let mut command = Command::new(hook.trim_end());
        pg_worker_core::git_test_support::configure_publication_build(
            &mut command,
            &target,
            &fixture.path().join("state"),
        );
        let mut child = command
            .current_dir(&root)
            .args(["fixture-remote", "fixture-url"])
            .env(
                "PATH",
                std::env::join_paths([
                    shadow.as_path(),
                    tools.as_path(),
                    Path::new("/usr/bin"),
                    Path::new("/bin"),
                ])
                .unwrap(),
            )
            .env("CARGO_HOME", &cargo_home)
            .env("XDG_CONFIG_HOME", fixture.path().join("config"))
            // A held lease is the case below: the hook waits a second for it, not half an hour.
            .env(pg_worker_core::cargo_lease_wait::BOUND_ENV, "1")
            .env_remove("PLANGRAPH_WRITER_LAUNCH_BASE")
            .env_remove("PLANGRAPH_SCRUB_WORDS")
            .env_remove("PLANGRAPH_SCRUB_RULES")
            .env_remove("PG_WRITER_MODEL")
            .env_remove("PG_WRITER_RUN_ID")
            .env(
                "CARGO_TARGET_DIR",
                if cfg!(target_os = "linux") {
                    fixture.path()
                } else {
                    &target
                },
            )
            .env(
                "CARGO_BUILD_BUILD_DIR",
                if cfg!(target_os = "linux") {
                    fixture.path()
                } else {
                    &target
                },
            )
            .env("PREFLIGHT_PYTHON", tools.join("delegate"))
            .env("PG_FIXTURE_PYTHON", &python)
            .env("PG_FIXTURE_STALE_BASE", stale_base)
            .env("PG_FIXTURE_ORIGIN", root.join("../upstream.git"))
            .env("PG_FIXTURE_REPO", &physical_root)
            .env("PG_FIXTURE_TARGET", &target)
            .env("PG_FIXTURE_POLICY", tools.join("plangraph"))
            .env("PG_FIXTURE_TEST", std::env::current_exe().unwrap())
            .env("PG_FIXTURE_EVENTS", &events)
            .env("PG_FIXTURE_DIRS", &build_dirs)
            .env("PG_FIXTURE_UPDATES", &updates)
            .env("PG_FIXTURE_FAIL_BUILD", if fail_build { "1" } else { "0" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let incompatible = run(false, &input, "");
    assert!(!incompatible.status.success(), "{incompatible:?}");
    assert!(String::from_utf8_lossy(&incompatible.stderr)
        .contains("managed pre-push requires the current plangraph CLI"));
    assert!(!events.exists());
    // A CLI installed before this change answers version 1 and is accepted as it always was.
    write(
        tools.join("plangraph"),
        b"#!/bin/sh\nprintf 'plangraph-managed-writer-hooks/1\\n'\n",
    );
    let output = run(false, &input, "");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&events).unwrap(), "build\ndelegate\n");
    assert_eq!(fs::read_to_string(&updates).unwrap(), input);
    // A spec publication on a plain topic branch takes the same managed path and the same release.
    let spec = root.join("docs/specs/lease-release.md");
    fs::create_dir_all(spec.parent().unwrap()).unwrap();
    fs::write(&spec, "spec\n").unwrap();
    assert!(git(&root, &["add", "docs/specs"]).status.success());
    assert!(git(
        &root,
        &["-c", "core.hooksPath=/dev/null", "commit", "-qm", "spec"]
    )
    .status
    .success());
    let spec_head = String::from_utf8(git(&root, &["rev-parse", "HEAD"]).stdout).unwrap();
    let spec_input = format!(
        "HEAD {} refs/heads/topic-spec {}\n",
        spec_head.trim(),
        "0".repeat(40)
    );
    // The delegate checks the lease before any gate and expects the gates to refuse this commit:
    // it has no Writer trailer and the base is not the pinned one.
    let output = run(false, &spec_input, head.trim());
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&updates).unwrap(), spec_input);
    assert!(git(&root, &["reset", "-q", "--hard", head.trim()])
        .status
        .success());
    fs::write(&events, "build\ndelegate\n").unwrap();
    let output = run(true, &input, "");
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(
        fs::read_to_string(&events).unwrap(),
        "build\ndelegate\nbuild\n"
    );
    #[cfg(target_os = "linux")]
    {
        let _lease = pg_worker_core::cargo_cache::try_exclusive_lease(&target)
            .unwrap()
            .unwrap();
        let output = run(false, &input, "");
        assert!(!output.status.success(), "{output:?}");
        assert!(!String::from_utf8_lossy(&output.stderr).is_empty());
        assert_eq!(
            fs::read_to_string(&events).unwrap(),
            "build\ndelegate\nbuild\n"
        );
    }
    let non_managed = input
        .replace("refs/heads/lane/one", "refs/heads/refs/heads/lane/one")
        .replace("refs/heads/batch-two", "refs/heads/beta-2");
    assert_eq!(run(false, &non_managed, "").status.code(), Some(42));
    assert_eq!(
        fs::read_to_string(&events).unwrap(),
        "build\ndelegate\nbuild\n"
    );
    let producer = fixture.path().join("producer");
    assert!(git(
        fixture.path(),
        &[
            "clone",
            upstream.to_str().unwrap(),
            producer.to_str().unwrap()
        ]
    )
    .status
    .success());
    assert!(git(
        &producer,
        &["commit", "--allow-empty", "-m", "next\n\nWriter: fixture"]
    )
    .status
    .success());
    let output = git(
        &producer,
        &[
            "push",
            "-q",
            upstream.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    assert!(git(
        &root,
        &[
            "fetch",
            "-q",
            "origin",
            "refs/heads/main:refs/remotes/origin/main"
        ]
    )
    .status
    .success());
    let next =
        String::from_utf8(git(&root, &["rev-parse", "refs/remotes/origin/main"]).stdout).unwrap();
    let input = input.replace(head.trim(), next.trim());
    let stale = run(false, &input, head.trim());
    assert!(
        stale.status.success()
            && String::from_utf8_lossy(&stale.stderr)
                .contains(pg_worker_core::writer_publish::PROTECTED_BASE_CHANGED),
        "{stale:?}"
    );
    let retry = run(false, &input, "");
    assert!(retry.status.success(), "{retry:?}");
    assert_eq!(
        fs::read_to_string(&events).unwrap(),
        "build\ndelegate\nbuild\nbuild\ndelegate\nbuild\ndelegate\n"
    );
    // Every cold build had a folder of its own, and each is gone after its build.
    let dirs = fs::read_to_string(&build_dirs).unwrap();
    let folders: Vec<&str> = dirs.lines().collect();
    assert!(folders.len() >= 4, "{folders:?}");
    for folder in &folders {
        assert!(!Path::new(folder).exists(), "{folder} was left");
    }
}

/// Use the real validator and a legacy delegate which echoes its received hook inputs.
fn fs_setup_managed_hook_fixture(root: &Path) {
    std::fs::create_dir_all(root.join("tools/hooks")).unwrap();
    std::fs::write(
        root.join("tools/ci_commit_gate.py"),
        include_bytes!("../../../tools/ci_commit_gate.py"),
    )
    .unwrap();
    pg_worker_core::executable_test_support::write_ready_executable(
        root.join("tools/hooks/pre-push"),
        b"#!/bin/sh\nprintf '%s %s %s %s\n' \"$1\" \"$2\" \"$PLANGRAPH_MANAGED_PUSH_REMOTE\" \"${PLANGRAPH_MANAGED_PUSH_POLICY-}\"\ncat\nexit 42\n",
    );
}

/// Migrate a stale stock pre-commit binary, refresh a stale managed link and reuse a current generation.
#[test]
fn writer_provenance_managed_reinstall_refreshes_pre_commit() {
    use pg_worker_core::executable_test_support::write_executable;
    use std::fs;
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    assert!(git(root, &["init", "-b", "main"]).status.success());
    fs_setup_managed_hook_fixture(root);
    let executable = env!("CARGO_BIN_EXE_commit-msg");
    let install = |mode: &str| {
        let output = Command::new(executable)
            .arg(mode)
            .arg(root)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let location = git(
            root,
            &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
        );
        std::path::PathBuf::from(String::from_utf8(location.stdout).unwrap().trim_end())
    };
    let stock = install("--install");
    let old = stock.join("pre-commit");
    let current = fs::read(executable).unwrap();
    let mut stale = current.clone();
    stale.extend_from_slice(b"old fixture");
    write_executable(&old, &stale);
    let first = install("--install-managed");
    assert_eq!(fs::read(first.join("pre-commit")).unwrap(), current);
    fs::remove_file(first.join("pre-commit")).unwrap();
    std::os::unix::fs::symlink(&old, first.join("pre-commit")).unwrap();
    let second = install("--install-managed");
    assert_ne!(first, second);
    assert!(!second.join("pre-commit").is_symlink());
    assert_eq!(fs::read(second.join("pre-commit")).unwrap(), current);
    assert_eq!(install("--install-managed"), second);
    let dangling = second.join("pre-commit");
    fs::remove_file(&dangling).unwrap();
    let removed_managed = first.join("commit-msg");
    fs::remove_file(&removed_managed).unwrap();
    std::os::unix::fs::symlink(&removed_managed, dangling).unwrap();
    let repaired = install("--install-managed");
    assert_ne!(repaired, second);
    assert_eq!(fs::read(repaired.join("pre-commit")).unwrap(), current);

    let custom = root.join("custom").join("pre-commit");
    fs::create_dir(custom.parent().unwrap()).unwrap();
    let hook = repaired.join("pre-commit");
    fs::remove_file(&hook).unwrap();
    std::os::unix::fs::symlink(&custom, &hook).unwrap();
    assert_eq!(install("--install-managed"), repaired);
    fs::write(repaired.join(".commit-msg-gate"), b"stale fixture").unwrap();
    let refreshed = install("--install-managed");
    assert_ne!(refreshed, repaired);
    assert_eq!(fs::read_link(refreshed.join("pre-commit")).unwrap(), custom);
    write_executable(&custom, "#!/bin/sh\nexit 0\n");
    assert_eq!(
        fs::read(refreshed.join("pre-commit")).unwrap(),
        fs::read(custom).unwrap()
    );
}

fn git(root: &Path, args: &[&str]) -> Output {
    pg_worker_core::git_test_support::command(root)
        .args(args)
        .env_remove("PG_WRITER_PLAN_ITEMS")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap()
}

/// A mapping in the worktree cannot satisfy docs-map coverage for staged source.
#[test]
fn commit_refuses_missing_staged_docs_mapping() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(git(root, &["init", "-b", "main"]).status.success());
    for directory in ["tools/hooks", "docs-map.d", "changelog.d", "rust", "docs"] {
        std::fs::create_dir_all(root.join(directory)).unwrap();
    }
    pg_worker_core::executable_test_support::write_executable(
        root.join("tools/ci_commit_gate.py"),
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ci_commit_gate.py"))
            .unwrap(),
    );
    std::fs::write(
        root.join("docs-map.d/policy"),
        "# enforce-after: 2000-01-01\n",
    )
    .unwrap();
    std::fs::write(root.join("docs-map.d/unmapped.json"), "[]\n").unwrap();
    assert!(git(root, &["add", "docs-map.d"]).status.success());
    let install = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
        .arg("--install")
        .arg(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");
    let base = git(root, &["commit", "-m", "base\n\nWriter: codex"]);
    assert!(base.status.success(), "{base:?}");
    let map = pg_worker_core::writer_docs_map::fragment_path("rust/example.rs");
    for (path, contents) in [
        ("rust/example.rs", "fn main() {}\n"),
        ("changelog.d/EXAMPLE.md", "- Add an example.\n"),
        ("docs/example.md", "# Example\n"),
        (&map, "rust/example.rs -> docs/example.md\n"),
    ] {
        std::fs::write(root.join(path), contents).unwrap();
    }
    assert!(git(root, &["add", "rust", "changelog.d"]).status.success());
    let commit = ["commit", "-m", "example\n\nWriter: codex"];
    let refused = git(root, &commit);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("unmapped source: rust/example.rs"),
        "{refused:?}"
    );
    assert!(git(root, &["add", &map, "docs"]).status.success());
    let accepted = git(root, &commit);
    assert!(accepted.status.success(), "{accepted:?}");
}

#[test]
fn installing_and_removing_a_lane_preserves_other_worktrees_hooks() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(git(root, &["init", "-b", "main"]).status.success());
    std::fs::create_dir_all(root.join("tools/hooks")).unwrap();
    std::fs::copy(
        source.join("tools/ci_commit_gate.py"),
        root.join("tools/ci_commit_gate.py"),
    )
    .unwrap();
    let pre_push = "tools/hooks/pre-push";
    pg_worker_core::executable_test_support::write_executable(
        root.join(pre_push),
        std::fs::read(source.join(pre_push)).unwrap(),
    );
    assert!(git(root, &["add", "."]).status.success());
    assert!(git(
        root,
        &["-c", "core.hooksPath=/dev/null", "commit", "-m", "fixture"]
    )
    .status
    .success());
    assert!(git(
        root,
        &["remote", "add", "origin", "https://example.invalid/public"]
    )
    .status
    .success());
    assert!(git(root, &["config", "core.hooksPath", "tools/hooks"])
        .status
        .success());
    let lane = tempfile::tempdir().unwrap();
    assert!(git(
        root,
        &["worktree", "add", "--detach", lane.path().to_str().unwrap()]
    )
    .status
    .success());
    // The legacy push installer must work before the Rust installer enables
    // worktreeConfig, even when a linked worktree already exists.
    assert_eq!(
        git(root, &["config", "--get", "extensions.worktreeConfig"])
            .status
            .code(),
        Some(1)
    );
    for checkout in [root, lane.path()] {
        let push_install = test_python::command()
            .arg(source.join("tools/check_push_gate.py"))
            .arg("--install")
            .arg(checkout)
            .env("PLANGRAPH_PUBLIC_REMOTES", "example.invalid")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(push_install.status.success(), "{push_install:?}");
    }
    assert_eq!(
        git(root, &["config", "--get", "extensions.worktreeConfig"])
            .status
            .code(),
        Some(1)
    );
    let install = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
        .arg("--install")
        .arg(lane.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");
    assert_eq!(
        String::from_utf8_lossy(
            &git(root, &["config", "--local", "--get", "core.hooksPath"]).stdout
        )
        .trim(),
        "tools/hooks"
    );
    let hooks = lane.path().join("tools/hooks");
    assert!(hooks.join("pre-commit").is_file());
    assert_eq!(
        String::from_utf8_lossy(&git(lane.path(), &["config", "--get", "core.hooksPath"]).stdout)
            .trim(),
        "tools/hooks"
    );
    assert!(git(
        lane.path(),
        &[
            "config",
            "--worktree",
            "core.hooksPath",
            hooks.to_str().unwrap()
        ]
    )
    .status
    .success());
    let push_install = test_python::command()
        .arg(source.join("tools/check_push_gate.py"))
        .arg("--install")
        .arg(lane.path())
        .env("PLANGRAPH_PUBLIC_REMOTES", "example.invalid")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(push_install.status.success(), "{push_install:?}");
    assert!(hooks.join("commit-msg").is_file());
    let rejected = git(lane.path(), &["commit", "--allow-empty", "-m", "x"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("missing Writer trailer"));
    assert!(git(
        root,
        &[
            "worktree",
            "remove",
            "--force",
            lane.path().to_str().unwrap()
        ]
    )
    .status
    .success());
    assert_eq!(
        String::from_utf8_lossy(&git(root, &["config", "--get", "core.hooksPath"]).stdout).trim(),
        "tools/hooks"
    );
    assert!(root.join("tools/hooks/pre-push").is_file());
    assert!(!root.join("tools/hooks/pre-commit").exists());
    let gate_path = root.join("tools/ci_commit_gate.py");
    let modern_gate = std::fs::read_to_string(&gate_path).unwrap();
    let legacy_gate = modern_gate.replace("add_parser('commit-message')", "add_parser('legacy')");
    assert_ne!(modern_gate, legacy_gate);
    std::fs::write(&gate_path, legacy_gate).unwrap();
    assert!(git(root, &["add", "tools/ci_commit_gate.py"])
        .status
        .success());
    assert!(git(root, &["commit", "-m", "legacy validator"])
        .status
        .success());
    std::fs::write(&gate_path, modern_gate).unwrap();
    assert!(git(root, &["add", "tools/ci_commit_gate.py"])
        .status
        .success());
    assert!(git(root, &["commit", "-m", "modern validator"])
        .status
        .success());
    let installed = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
        .arg("--install")
        .arg(root)
        .output()
        .unwrap();
    assert!(installed.status.success(), "{installed:?}");
    assert!(git(root, &["checkout", "--detach", "HEAD~1"])
        .status
        .success());
    let valid = git(
        root,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "older branch\n\nWriter: codex",
        ],
    );
    assert!(valid.status.success(), "{valid:?}");
    let invalid = git(root, &["commit", "--allow-empty", "-m", "x"]);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("missing Writer trailer"));
}

/// Reinstall a managed pre-commit even after commit-msg has moved to another build.
#[test]
fn reinstall_refreshes_a_stale_pre_commit_and_preserves_a_custom_hook() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    assert!(git(root, &["init", "-b", "main"]).status.success());
    let hooks = root.join("tools/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::copy(
        source.join("tools/ci_commit_gate.py"),
        root.join("tools/ci_commit_gate.py"),
    )
    .unwrap();
    let install = || {
        let output = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
            .args(["--install", root.to_str().unwrap()])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    install();
    let pre_commit = hooks.join("pre-commit");
    let current = std::fs::read(hooks.join("commit-msg")).unwrap();
    let mut stale = current.clone();
    stale.extend_from_slice(b"previous build");
    pg_worker_core::executable_test_support::write_executable(&pre_commit, stale);
    install();
    assert!(std::fs::read(&pre_commit).unwrap() == current);

    let legacy = b"\0PG_WRITER_PLAN_ITEMS\0cannot configure worktree Git hooks";
    for name in ["commit-msg", "pre-commit"] {
        pg_worker_core::executable_test_support::write_executable(hooks.join(name), legacy);
    }
    install();
    assert!(std::fs::read(&pre_commit).unwrap() == current);

    pg_worker_core::executable_test_support::write_executable(&pre_commit, legacy);
    assert_ne!(std::fs::read(hooks.join("commit-msg")).unwrap(), legacy);
    install();
    assert!(std::fs::read(&pre_commit).unwrap() == current);

    let custom = b"#!/bin/sh\nexit 0\n";
    pg_worker_core::executable_test_support::write_executable(&pre_commit, custom);
    install();
    assert_eq!(std::fs::read(&pre_commit).unwrap(), custom);
}

/// Catch a staged private word through the installed hook and the CI tree scanner.
#[test]
fn installed_public_scrub_and_ci_refuse_private_words_without_echoing_them() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(git(root, &["init", "-b", "main"]).status.success());
    std::fs::create_dir_all(root.join("tools/hooks")).unwrap();
    std::fs::create_dir(root.join("tools/split")).unwrap();
    for file in [
        "ci_commit_gate.py",
        "preflight_private_scrub.py",
        "split/make_public.py",
        "split/scrub_check.py",
        "split/manifest.toml",
        "split/scrub_ci.toml",
    ] {
        let contents = std::fs::read(source.join(file)).unwrap();
        std::fs::write(root.join("tools").join(file), contents).unwrap();
    }
    assert!(git(root, &["commit", "--allow-empty", "-m", "fixture"])
        .status
        .success());
    let install = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
        .args(["--install", root.to_str().unwrap()])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");

    let word = "fixture-violet-parade";
    let config = tempfile::tempdir().unwrap();
    let words = config.path().join("plangraph/scrub-words.txt");
    std::fs::create_dir(words.parent().unwrap()).unwrap();
    std::fs::write(&words, word).unwrap();
    let file = root.join("fixture.txt");
    std::fs::write(&file, word).unwrap();
    assert!(git(root, &["add", "fixture.txt"]).status.success());

    // The worktree was cleaned after staging. Git must still refuse the index.
    std::fs::write(&file, "clean\n").unwrap();
    let hook = pg_worker_core::git_test_support::command(root)
        .args(["commit", "-m", "fixture\n\nWriter: codex"])
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env_remove("PG_WRITER_PLAN_ITEMS")
        .env_remove("PLANGRAPH_SCRUB_WORDS")
        .env("XDG_CONFIG_HOME", config.path())
        .output()
        .unwrap();
    let refuse = |output: Output| {
        assert!(!output.status.success());
        let streams = [output.stdout, output.stderr].concat();
        let diagnostic = String::from_utf8_lossy(&streams);
        assert!(!diagnostic.contains(word));
        assert!(
            diagnostic.contains("fixture.txt:1: private-word"),
            "{diagnostic}"
        );
    };
    refuse(hook);

    let scan = || {
        test_python::command()
            .current_dir(root)
            .args([
                "tools/split/scrub_check.py",
                ".",
                "--rules",
                "tools/split/manifest.toml",
                "--rules",
                "tools/split/scrub_ci.toml",
                "--words",
            ])
            .arg(&words)
            .output()
            .unwrap()
    };
    assert!(scan().status.success());
    std::fs::write(&file, word).unwrap();
    refuse(scan());
    std::fs::remove_file(&words).unwrap();
    assert_eq!(scan().status.code(), Some(2));
}
