//! Git fixture isolation shared by unit tests and feature-gated integration tests.
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const GIT_ENTRY: &str = ".git";

/// Redirect HOME and USERPROFILE to the same temporary directory on every platform.
pub fn set_fixture_home(command: &mut Command, root: &Path) {
    command.env("HOME", root).env("USERPROFILE", root);
}

/// Give a protected policy build fixture its own target and disk-pressure state.
pub fn configure_publication_build(command: &mut Command, target: &Path, state: &Path) {
    command
        .env("PLANGRAPH_CARGO_TARGET_DIR", target)
        .env("PLANGRAPH_SPAWN_STATE", state)
        .env("XDG_STATE_HOME", state)
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .env_remove("PLANGRAPH_BUILD_DRIVE_POLICY")
        .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET")
        .env_remove("PG_TEST_BUILD_MOUNT");
}

/// Discard all caller Git controls, including hook redirects and config injection.
/// HOME and XDG paths belong to the fixture; neither host config nor hooks participate.
pub fn configure(command: &mut Command, root: &Path) {
    assert!(
        common_dir(root)
            .is_none_or(|dir| Some(dir) != common_dir(Path::new(env!("CARGO_MANIFEST_DIR")))),
        "Git fixture must not operate on the source repository or its worktrees"
    );
    let mut keys: Vec<_> = std::env::vars_os().map(|(key, _)| key).collect();
    keys.extend(command.get_envs().map(|(key, _)| key.to_owned()));
    for key in keys {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(key);
        }
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    set_fixture_home(command, root);
    command
        // Parallel tests may inject config after the environment scan, so
        // suppress these entry points even when they were absent at configure.
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .current_dir(root)
        .stdin(Stdio::null())
        .env("XDG_CONFIG_HOME", root.join(".config"))
        .env("XDG_STATE_HOME", root.join(".local/state"))
        .env("XDG_CACHE_HOME", root.join(".cache"))
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_SYSTEM", null)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com");
}

// Read metadata directly: invoking Git here would itself inherit hook redirects.
fn common_dir(root: &Path) -> Option<std::path::PathBuf> {
    let root = root.canonicalize().ok()?;
    for ancestor in root.ancestors() {
        let entry = ancestor.join(GIT_ENTRY);
        let metadata = if entry.is_dir() {
            entry
        } else if entry.is_file() {
            ancestor.join(
                std::fs::read_to_string(entry)
                    .ok()?
                    .strip_prefix("gitdir:")?
                    .trim(),
            )
        } else {
            continue;
        };
        let common = metadata.join("commondir");
        return if common.is_file() {
            metadata
                .join(std::fs::read_to_string(common).ok()?.trim())
                .canonicalize()
                .ok()
        } else {
            metadata.canonicalize().ok()
        };
    }
    None
}

pub fn command(root: &Path) -> Command {
    let mut command = Command::new("git");
    configure(&mut command, root);
    command
}

/// An isolated checkout with an empty pinned main tree for ordinary launch fixtures.
pub fn main_checkout() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q"][..],
        &["commit", "--allow-empty", "-qm", "fixture main"][..],
        &["update-ref", "refs/remotes/origin/main", "HEAD"][..],
    ] {
        assert!(command(repo.path()).args(args).status().unwrap().success());
    }
    repo
}

/// Name `pinned` as this host's main checkout in a registry under `config_home`.
pub fn host_registry(config_home: &Path, pinned: &Path, state: &Path) -> PathBuf {
    let registry = config_home.join("plangraph/hosts.json");
    std::fs::create_dir_all(registry.parent().unwrap()).unwrap();
    let hosts = serde_json::json!({
        "version":1, "self":"a", "hosts":[{"id":"a","aliases":[],"transport":"local","os":"linux",
        "state_dir":state.join("state"),
        "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
        "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1,"roles":["implement"],
        "repos":{"plangraph":{"root":pinned,"worktrees_root":state.join("trees"),
        "remote":"git@example.invalid:fixture/plangraph.git","import_roots":[],"cache_env":{}}}}]
    });
    std::fs::write(&registry, hosts.to_string()).unwrap();
    registry
}

/// A plangraph clone without hooks, the pinned checkout and a stand-in for its installer.
pub struct WriterClone {
    pub clone: PathBuf,
    /// The hooks directory of the pinned checkout.
    pub hooks: PathBuf,
    pub registry: PathBuf,
    /// The `XDG_CONFIG_HOME` under which the registry is this host's.
    pub config_home: PathBuf,
    /// Holds `cargo`, which builds and runs the stand-in `commit-msg` installer.
    pub tools: PathBuf,
}

/// Build the writer-hooks fixture. The installed stand-in pre-push records each push beside itself.
pub fn writer_clone(root: &Path) -> WriterClone {
    use crate::executable_test_support::write_ready_executable;
    let root = root.canonicalize().unwrap();
    let pinned = root.join("pinned");
    let clone = root.join("clone");
    let tools = root.join("tools");
    let config_home = root.join("config");
    std::fs::create_dir_all(pinned.join("tools/hooks")).unwrap();
    std::fs::create_dir_all(&tools).unwrap();
    write_ready_executable(pinned.join("tools/hooks/pre-push"), b"#!/bin/sh\nexit 0\n");
    write_ready_executable(
        tools.join("cargo"),
        br#"#!/bin/sh
tools=$(dirname "$0")
case "$1" in
build) printf '{"reason":"compiler-artifact","target":{"name":"commit-msg"},"executable":"%s/commit-msg"}\n' "$tools" ;;
run) while [ "$1" != -- ]; do shift; done; shift; exec "$tools/commit-msg" "$@" ;;
esac
"#,
    );
    let version = crate::writer_publish::MANAGED_HOOK_VERSION;
    write_ready_executable(
        tools.join("commit-msg"),
        format!(
            r#"#!/bin/sh
[ "$1" = --install-managed ] || exit 0
set -e
hooks=$(git -C "$2" rev-parse --path-format=absolute --git-dir)/pg-managed-hooks-fixture
mkdir -p "$hooks"
printf '#!/bin/sh\n# {version}\n[ -z "$1" ] || echo ran >> "$0.ran"\n' > "$hooks/pre-push"
cp "$hooks/pre-push" "$hooks/commit-msg"
chmod +x "$hooks/pre-push" "$hooks/commit-msg"
printf %s '{version}' > "$hooks/.managed-version"
git -C "$2" config extensions.worktreeConfig true
git -C "$2" config --worktree core.hooksPath "$hooks"
"#
        ),
    );
    for path in ["tools/hooks/pre-push", "rust/pg-spawnd/Cargo.toml"] {
        std::fs::create_dir_all(clone.join(path).parent().unwrap()).unwrap();
        std::fs::write(clone.join(path), "").unwrap();
    }
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "."],
        &["commit", "-qm", "base"],
    ] {
        assert!(command(&clone).args(args).status().unwrap().success());
    }
    let registry = host_registry(&config_home, &pinned, &root);
    WriterClone {
        clone,
        hooks: pinned.join("tools/hooks"),
        registry,
        config_home,
        tools,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "Git fixture must not operate on the source repository")]
    fn fixture_refuses_source_repository() {
        command(Path::new(env!("CARGO_MANIFEST_DIR")));
    }

    #[test]
    #[should_panic(expected = "Git fixture must not operate on the source repository")]
    fn fixture_refuses_linked_source_repository() {
        let root = tempfile::tempdir().unwrap();
        let metadata = root.path().join("metadata");
        std::fs::create_dir(&metadata).unwrap();
        std::fs::write(root.path().join(GIT_ENTRY), "gitdir: metadata\n").unwrap();
        let source = common_dir(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        std::fs::write(metadata.join("commondir"), source.to_str().unwrap()).unwrap();
        command(root.path());
    }

    #[test]
    fn late_parent_git_config_cannot_poison_configured_fixture() {
        const CHILD: &str = "PG_LATE_GIT_CONFIG_FIXTURE";
        if std::env::var_os(CHILD).is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "git_test_support::tests::late_parent_git_config_cannot_poison_configured_fixture", "--nocapture"])
                .env(CHILD, "1")
                .env_remove("GIT_CONFIG_COUNT")
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let fixture = tempfile::tempdir().unwrap();
        let mut git = command(fixture.path());
        // Only this single-test child changes the process environment. Model
        // an unrelated parallel test changing Git controls after configure.
        std::env::set_var("GIT_CONFIG_COUNT", "bogus");
        let output = git.args(["config", "--list"]).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn configure_removes_explicit_redirects_and_config_injection() {
        let fixture = tempfile::tempdir().unwrap();
        let mut git = Command::new("git");
        git.env("GIT_DIR", fixture.path().join("missing-repository"))
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "user.name")
            .env("GIT_CONFIG_VALUE_0", "hostile");
        configure(&mut git, fixture.path());
        let output = git.args(["config", "--get", "user.name"]).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        for key in [
            "GIT_DIR",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
        ] {
            assert!(git
                .get_envs()
                .any(|(name, value)| name == key && value.is_none()));
        }
    }

    #[test]
    fn fixture_overrides_caller_git_controls() {
        let root = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("git");
        cmd.env("GIT_DIR", "/caller/repo")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "core.hooksPath")
            .env("GIT_CONFIG_VALUE_0", "/caller/hooks");
        configure(&mut cmd, root.path());
        let vars: std::collections::BTreeMap<_, _> = cmd.get_envs().collect();
        for key in [
            "GIT_DIR",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
        ] {
            assert_eq!(vars[std::ffi::OsStr::new(key)], None);
        }
        assert_eq!(cmd.get_current_dir(), Some(root.path()));
        assert_eq!(
            vars[std::ffi::OsStr::new("HOME")],
            Some(root.path().as_os_str())
        );
        assert_eq!(
            vars[std::ffi::OsStr::new("GIT_CONFIG_NOSYSTEM")],
            Some(std::ffi::OsStr::new("1"))
        );
    }

    #[test]
    fn fixture_git_can_commit_with_pinned_identity() {
        let root = tempfile::tempdir().unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["commit", "-qm", "fixture", "--allow-empty"],
        ] {
            let out = command(root.path()).args(args).output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let out = command(root.path())
            .args(["log", "-1", "--format=%an <%ae>"])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim(),
            "tester <t@example.com>"
        );
    }
}
