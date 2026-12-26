#![cfg(unix)]
//! Each launch path gives the worktree it starts in hooks that run on a real push.
#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::executable_test_support::write_ready_executable;
use pg_worker_core::git_test_support::{
    command, configure, configure_publication_build, host_registry,
};
use pg_worker_core::writer_hooks;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const DELEGATE: &str = "delegate_checks_the_pushed_rows";
const PRIVATE_WORD: &str = "zebraquartz";

/// Stand in for the legacy hook: run the policy check the real one hands to `plangraph`.
#[test]
fn delegate_checks_the_pushed_rows() {
    if std::env::var_os("PG_FIXTURE_DELEGATE").is_none() {
        return;
    }
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let base = run(Path::new("."), &["rev-parse", "refs/remotes/origin/main"]);
    for row in input.lines() {
        let fields: Vec<_> = row.split_whitespace().collect();
        let args = [fields[2], fields[3], &base, fields[1]].map(String::from);
        let code = pg_hook::pre_push::run(&args);
        if code != 0 {
            std::process::exit(code);
        }
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    registry: PathBuf,
}

/// Run fixture Git without hooks and return its trimmed output.
fn run(root: &Path, args: &[&str]) -> String {
    let output = command(root)
        .args(["-c", "core.hooksPath="])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

impl Fixture {
    /// A published plangraph `main`, a pinned checkout and the stand-ins for Cargo and Python.
    fn new() -> Self {
        Self::with_legacy(b"#!/bin/sh\nexit 0\n", &[])
    }

    /// Seed the protected base with the legacy hook and any tools it invokes.
    fn with_legacy(legacy: &[u8], extra: &[(&str, &[u8])]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let seed = root.join("seed");
        fs::create_dir(&seed).unwrap();
        for (name, bytes) in [
            (
                "tools/ci_commit_gate.py",
                include_bytes!("../../../tools/ci_commit_gate.py").as_slice(),
            ),
            (
                "tools/split/scrub_check.py",
                include_bytes!("../../../tools/split/scrub_check.py").as_slice(),
            ),
            (
                "tools/split/make_public.py",
                include_bytes!("../../../tools/split/make_public.py").as_slice(),
            ),
            ("tools/ci_commit_exempt.txt", &[]),
            ("tools/check_new_code_lang.py", &[]),
            ("tools/split/manifest.toml", &[]),
            ("tools/split/scrub_ci.toml", &[]),
            ("rust/pg-policy/Cargo.toml", &[]),
            ("rust/pg-spawnd/Cargo.toml", &[]),
        ]
        .into_iter()
        .chain(extra.iter().copied())
        {
            write(&seed.join(name), bytes);
        }
        for checkout in [&seed, &root.join("pinned")] {
            fs::create_dir_all(checkout.join("tools/hooks")).unwrap();
            write_ready_executable(checkout.join("tools/hooks/pre-push"), legacy);
        }
        run(&seed, &["init", "-q", "-b", "main"]);
        run(&seed, &["add", "."]);
        run(&seed, &["commit", "-qm", "base"]);
        run(&root, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        run(
            &seed,
            &["push", "-q", "../remote.git", "HEAD:refs/heads/main"],
        );

        let tools = root.join("cargo-home/bin");
        fs::create_dir_all(&tools).unwrap();
        let policy = root.join("policy");
        write_ready_executable(&policy, b"#!/bin/sh\nexit 0\n");
        write_ready_executable(
            tools.join("cargo"),
            format!(
                "#!/bin/sh\nif [ -n \"${{PG_FIXTURE_CARGO_LOG:-}}\" ]; then printf '%s\\n' \"$1\" >> \"$PG_FIXTURE_CARGO_LOG\"; fi\n\
                 case \"$*\" in\n*pg-hook*) name=commit-msg built='{}' ;;\n\
                 *) name=pg-policy built='{}' ;;\nesac\n\
                 printf '{{\"reason\":\"compiler-artifact\",\"target\":{{\"name\":\"%s\",\"kind\":[\"bin\"]}},\"executable\":\"%s\"}}\\n' \"$name\" \"$built\"\n",
                env!("CARGO_BIN_EXE_commit-msg"),
                policy.display()
            ),
        );
        write_ready_executable(
            tools.join("plangraph"),
            format!(
                r#"#!/bin/sh
case "$2:$PG_FIXTURE_SCENARIO" in
--changelog-docs:*) exec "$3" "$4" --base "$5" --head "$6" --warn-only ;;
*:tampered) [ "$2" = --managed-policy-version ] || exec "$PG_FIXTURE_TEST" --ignored --exact alter_prepared_policy ;;
esac
printf '%s\n' '{}'
"#,
                pg_worker_core::writer_publish::MANAGED_HOOK_VERSION
            ),
        );
        write_ready_executable(tools.join("gh"), b"#!/bin/sh\nprintf '[]\\n'\n");
        write_ready_executable(
            tools.join("python-stand-in"),
            format!(
                r#"#!/bin/sh
case "$PG_FIXTURE_SCENARIO:$4" in
    :*/tools/hooks/pre-push) PG_FIXTURE_DELEGATE=1 exec "$PG_FIXTURE_TEST" --exact {DELEGATE} --nocapture ;;
esac
if [ "$PG_FIXTURE_SCENARIO:$1:${{2##*/}}" = size-timeout:-I:check_file_size.py ]; then
    exec sleep 120
fi
exec "$PG_FIXTURE_PYTHON" "$@"
"#
            ),
        );
        let words = root.join("config/plangraph/scrub-words.txt");
        write(&words, format!("{PRIVATE_WORD}\n").as_bytes());
        fs::set_permissions(&words, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let registry = host_registry(&root.join("launcher"), &root.join("pinned"), &root);
        Self {
            _directory: directory,
            root,
            registry,
        }
    }

    fn clone(&self, name: &str) -> PathBuf {
        run(&self.root, &["clone", "-q", "remote.git", name]);
        self.root.join(name)
    }

    fn linked(&self, clone: &Path, name: &str) -> PathBuf {
        let linked = self.root.join(name);
        let path = linked.to_str().unwrap();
        run(
            clone,
            &["worktree", "add", "-q", "--detach", path, "origin/main"],
        );
        linked
    }

    fn cargo(&self) -> Command {
        Command::new(self.root.join("cargo-home/bin/cargo"))
    }

    /// Commit `content` and push it to a lane branch through whatever hooks Git finds.
    fn push(&self, checkout: &Path, content: &str, branch: &str) -> Output {
        write(&checkout.join(format!("{branch}.txt")), content.as_bytes());
        run(checkout, &["add", "."]);
        run(
            checkout,
            &["commit", "-qm", "fixture change\n\nWriter: codex/gpt-test"],
        );
        self.push_command(checkout)
            .args(["push", "origin", &format!("HEAD:refs/heads/lane/{branch}")])
            .output()
            .unwrap()
    }

    /// Configure a push with the fixture tools and an isolated policy build.
    fn push_command(&self, checkout: &Path) -> Command {
        let mut push = command(checkout);
        configure_publication_build(&mut push, &self.root.join("target"), &self.root);
        let tools = self.root.join("cargo-home/bin");
        push.env(
            "PATH",
            std::env::join_paths([tools.as_path(), Path::new("/usr/bin"), Path::new("/bin")])
                .unwrap(),
        )
        .env("CARGO_HOME", self.root.join("cargo-home"))
        .env("XDG_CONFIG_HOME", self.root.join("config"))
        .env("PREFLIGHT_PYTHON", tools.join("python-stand-in"))
        .env("PG_FIXTURE_PYTHON", test_python::command().get_program())
        .env("PG_FIXTURE_TEST", std::env::current_exe().unwrap())
        .env_remove("PLANGRAPH_SCRUB_WORDS")
        .env_remove("PLANGRAPH_SCRUB_RULES")
        .env_remove("PLANGRAPH_WRITER_LAUNCH_BASE")
        .env_remove("PG_WRITER_PLAN_ITEMS")
        .env_remove("PG_WRITER_MODEL")
        .env_remove("PG_WRITER_RUN_ID")
        .env_remove("PREFLIGHT_SKIP");
        push
    }

    fn published(&self, branch: &str) -> bool {
        !run(
            &self.root.join("remote.git"),
            &["for-each-ref", &format!("refs/heads/lane/{branch}")],
        )
        .is_empty()
    }

    /// An ordinary lane push passes, a private word is refused, a worktree added later runs the hooks.
    fn assert_hooks_run(&self, clone: &Path, path: &str) {
        let clean = self.push(clone, "ordinary content\n", path);
        assert!(clean.status.success(), "{path}: {clean:?}");
        assert!(self.published(path));
        let second = self.linked(clone, &format!("{path}-second"));
        for (checkout, branch) in [(clone, "planted"), (&second, "second")] {
            let branch = format!("{path}-{branch}");
            let refused = self.push(checkout, &format!("{PRIVATE_WORD}\n"), &branch);
            let report = String::from_utf8_lossy(&refused.stderr);
            assert!(!refused.status.success(), "{branch}: {report}");
            assert!(report.contains("private-word"), "{branch}: {report}");
            assert!(!report.contains(PRIVATE_WORD), "{branch}: {report}");
            assert!(!self.published(&branch));
        }
    }
}

/// The hand launch starts in a fresh clone, the attended one in a clone with a worktree setting.
#[test]
fn hand_and_attended_launches_run_the_managed_hooks_on_push() {
    let fixture = Fixture::new();
    for path in ["hand", "attended"] {
        let clone = fixture.clone(path);
        if path == "attended" {
            run(&clone, &["config", "extensions.worktreeConfig", "true"]);
            let setting = ["config", "--worktree", "core.hooksPath", "tools/hooks"];
            run(&clone, &setting);
        }
        writer_hooks::arm(&clone, &fixture.registry, fixture.cargo()).unwrap();
        fixture.assert_hooks_run(&clone, path);
    }
}

/// The native writer installs into a linked worktree; the host checkout keeps its own setting.
#[test]
fn a_native_writer_worktree_installs_hooks_for_itself_only() {
    let fixture = Fixture::new();
    let host = fixture.clone("host");
    let worktree = fixture.linked(&host, "native");
    writer_hooks::install(
        &fixture.root.join("pinned"),
        &worktree,
        fixture.cargo(),
        |installer| {
            let mut command = Command::new(installer);
            configure(&mut command, &worktree);
            command
        },
    )
    .unwrap();
    fixture.assert_hooks_run(&worktree, "native");
    let setting = |checkout: &Path| {
        command(checkout)
            .args(["config", "--get", "core.hooksPath"])
            .status()
            .unwrap()
            .success()
    };
    assert!(setting(&worktree));
    assert!(!setting(&host));
}

/// Replay the protected legacy hook through the installed managed entry point.
#[test]
fn installed_hook_reuses_policy_for_the_changelog_warning() {
    let hook = include_str!("../../../tools/hooks/pre-push");
    // Use the same refusal handler with a shorter file-size deadline.
    let legacy = hook.replacen("text=True, timeout=60)", "text=True, timeout=2)", 1);
    assert_ne!(hook, legacy);
    let fixture = Fixture::with_legacy(
        legacy.as_bytes(),
        &[
            (
                "tools/check_file_size.py",
                include_bytes!("../../../tools/check_file_size.py"),
            ),
            (
                "tools/check_changelog_docs.py",
                include_bytes!("../../../tools/check_changelog_docs.py"),
            ),
        ],
    );
    let root = fixture.clone("clone");
    write(&root.join("note.txt"), b"Fixture note.\n");
    run(&root, &["add", "note.txt"]);
    run(
        &root,
        &[
            "commit",
            "-qm",
            "note\n\nPlan-Item: plangraph:TEST\nWriter: codex/test",
        ],
    );
    writer_hooks::arm(&root, &fixture.registry, fixture.cargo()).unwrap();

    let policy = fixture.root.join("policy");
    write_ready_executable(
        &policy,
        b"#!/bin/sh\n[ \"$1\" = --check-changelog-docs ] || exit 98\n[ \"$PG_FIXTURE_SCENARIO\" != docs-timeout ] || exec sleep 120\nprintf 'prepared changelog policy ran\\n'\n",
    );
    let override_policy = fixture.root.join("override-policy");
    write_ready_executable(
        &override_policy,
        b"#!/bin/sh\nprintf 'caller policy ran\\n'\n",
    );
    let cargo_log = fixture.root.join("cargo.log");
    let push = |scenario: &str, override_policy: Option<&Path>| {
        fs::write(&cargo_log, []).unwrap();
        let mut push = fixture.push_command(&root);
        for key in ["PG_POLICY_BIN", "PG_CHANGELOG_DOCS_BIN"] {
            if let Some(policy) = override_policy {
                push.env(key, policy);
            } else {
                push.env_remove(key);
            }
        }
        let output = push
            .args([
                "push",
                "origin",
                &format!("HEAD:refs/heads/batch-{scenario}"),
            ])
            .env("PG_FIXTURE_CARGO_LOG", &cargo_log)
            .env("PG_FIXTURE_SCENARIO", scenario)
            .output()
            .unwrap();
        assert_eq!(fs::read_to_string(&cargo_log).unwrap(), "build\n");
        output
    };
    for (scenario, success, expected) in [
        ("ordinary", true, "prepared changelog policy ran"),
        ("override", true, "prepared changelog policy ran"),
        (
            "docs-timeout",
            true,
            "warning: check-changelog-docs: command timed out",
        ),
        ("tampered", true, "missing or stale protected policy"),
        (
            "size-timeout",
            false,
            "pre-push: subprocess timeout: push refused",
        ),
    ] {
        let override_policy = (scenario == "override").then_some(override_policy.as_path());
        let output = push(scenario, override_policy);
        let diagnostics = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), success, "{diagnostics}");
        assert!(diagnostics.contains(expected), "{diagnostics}");
        for unexpected in ["caller policy ran", "tampered policy ran"] {
            assert!(!diagnostics.contains(unexpected), "{diagnostics}");
        }
    }
}

/// Replace the staged executable after preparation and before the advisory step.
#[test]
#[ignore = "entry point for the managed hook fixture"]
fn alter_prepared_policy() {
    let path = std::env::var_os(pg_hook::pre_push::MANAGED_POLICY).unwrap();
    let record: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    fs::write(
        record["executable"].as_str().unwrap(),
        b"#!/bin/sh\nprintf 'tampered policy ran\\n'\n",
    )
    .unwrap();
}
