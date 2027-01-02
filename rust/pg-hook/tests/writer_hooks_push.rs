#![cfg(unix)]
//! Each launch path gives the worktree it starts in hooks that run on a real push.
#[cfg(target_os = "linux")]
#[path = "writer_hooks_push/lease.rs"]
mod lease;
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
        #[cfg(target_os = "linux")]
        lease::delegate_preflight(&base, fields[1]);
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
        ] {
            write(&seed.join(name), bytes);
        }
        for checkout in [&seed, &root.join("pinned")] {
            fs::create_dir_all(checkout.join("tools/hooks")).unwrap();
            write_ready_executable(
                checkout.join("tools/hooks/pre-push"),
                b"#!/bin/sh\nexit 0\n",
            );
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
                "#!/bin/sh\n[ \"$1\" != clippy ] || exec git diff --check HEAD^ HEAD\n\
                 if [ -n \"$PG_FIXTURE_PREFLIGHT_CLI\" ]; then\n\
                   flock -n -x -E 73 \"$CARGO_TARGET_DIR.plangraph-lock\" true\n\
                   [ \"$?\" -eq 73 ] || exit 74\n\
                 fi\ncase \"$*\" in\n*pg-hook*) name=commit-msg built='{}' ;;\n\
                 *) name=pg-policy built='{}' ;;\nesac\n\
                 printf '{{\"reason\":\"compiler-artifact\",\"target\":{{\"name\":\"%s\",\"kind\":[\"bin\"]}},\"executable\":\"%s\"}}\\n' \"$name\" \"$built\"\n",
                env!("CARGO_BIN_EXE_commit-msg"),
                policy.display()
            ),
        );
        write_ready_executable(
            tools.join("plangraph"),
            format!(
                "#!/bin/sh\nprintf '{}\\n'\n",
                pg_worker_core::writer_publish::MANAGED_HOOK_VERSION
            ),
        );
        write_ready_executable(tools.join("gh"), b"#!/bin/sh\nprintf '[]\\n'\n");
        write_ready_executable(
            tools.join("python-stand-in"),
            format!(
                "#!/bin/sh\ncase \"$4\" in\n*/tools/hooks/pre-push) PG_FIXTURE_DELEGATE=1 \
                 exec \"$PG_FIXTURE_TEST\" --exact {DELEGATE} --nocapture ;;\nesac\n\
                 exec \"$PG_FIXTURE_PYTHON\" \"$@\"\n"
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

    /// Commit `content` and push it through the installed Git hooks.
    fn push(&self, checkout: &Path, content: &str, branch: &str) -> Output {
        self.commit(checkout, branch, content);
        self.push_command(checkout, &format!("lane/{branch}"))
            .output()
            .unwrap()
    }

    /// Stamp an attributed change in the synthetic checkout.
    fn commit(&self, checkout: &Path, name: &str, content: &str) {
        write(&checkout.join(format!("{name}.txt")), content.as_bytes());
        run(checkout, &["add", "."]);
        run(
            checkout,
            &[
                "commit",
                "-qm",
                "fixture change\n\nWriter: codex run-fixture",
            ],
        );
        // The hook holds a writer push to the stored order: review first, then tests.
        let head = run(checkout, &["rev-parse", "HEAD"]);
        let base = run(checkout, &["rev-parse", "HEAD~1"]);
        pg_worker_core::review_order::store_review(checkout, &head, &base, "review-fixture", 10.0)
            .unwrap();
        pg_worker_core::review_order::store_tests(checkout, &head, true, 11.0).unwrap();
    }

    /// Run a push with this fixture's tools, home and target.
    fn push_command(&self, checkout: &Path, branch: &str) -> Command {
        let mut push = command(checkout);
        configure_publication_build(&mut push, &self.root.join("target"), &self.root);
        let tools = self.root.join("cargo-home/bin");
        push.args(["push", "origin", &format!("HEAD:refs/heads/{branch}")])
            .env(
                "PATH",
                std::env::join_paths([tools.as_path(), Path::new("/usr/bin"), Path::new("/bin")])
                    .unwrap(),
            )
            .env("CARGO_HOME", self.root.join("cargo-home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("PREFLIGHT_PYTHON", tools.join("python-stand-in"))
            .env("PG_FIXTURE_PYTHON", test_python::command().get_program())
            .env("PG_FIXTURE_TEST", std::env::current_exe().unwrap())
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env_remove("PG_FIXTURE_PREFLIGHT_CLI")
            .env_remove("PLANGRAPH_SCRUB_WORDS")
            .env_remove("PLANGRAPH_SCRUB_RULES")
            .env_remove("PLANGRAPH_WRITER_LAUNCH_BASE")
            .env_remove("PG_WRITER_PLAN_ITEMS")
            .env_remove("PG_WRITER_MODEL")
            .env_remove("PG_WRITER_RUN_ID");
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

/// A push of hosted main adds no commit: the lane is created without an order; one commit more needs it.
#[test]
fn a_push_of_hosted_main_creates_the_lane_and_a_commit_more_needs_its_order() {
    let fixture = Fixture::new();
    let clone = fixture.clone("hosted");
    writer_hooks::arm(&clone, &fixture.registry, fixture.cargo()).unwrap();
    let push = |branch: &str| {
        let mut command = fixture.push_command(&clone, &format!("lane/{branch}"));
        command.env("PG_WRITER_RUN_ID", "run-fixture");
        command.output().unwrap()
    };
    let fresh = push("fresh");
    assert!(fresh.status.success(), "{fresh:?}");
    assert!(fixture.published("fresh"));
    write(&clone.join("more.txt"), b"more\n");
    run(&clone, &["add", "."]);
    run(
        &clone,
        &["commit", "-qm", "more\n\nWriter: codex run-fixture"],
    );
    let more = push("more");
    let report = String::from_utf8_lossy(&more.stderr);
    assert!(
        !more.status.success() && report.contains("review order"),
        "{report}"
    );
    assert!(!fixture.published("more"));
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

/// The landing hook requirement upgrades an existing linked clone before Git can push it.
#[test]
fn landing_hook_requirement_upgrades_an_existing_managed_clone_before_push() {
    const CHILD: &str = "PG_FIXTURE_LANDING_REGISTRY";
    if let Some(registry) = std::env::var_os(CHILD) {
        writer_hooks::require(&std::env::current_dir().unwrap(), Path::new(&registry)).unwrap();
        return;
    }
    let fixture = Fixture::new();
    let source = fixture.clone("landing-host");
    let checkout = fixture.linked(&source, "landing");
    let git_dir = run(&checkout, &["rev-parse", "--absolute-git-dir"]);
    let hooks = Path::new(&git_dir).join("pg-managed-hooks-old");
    fs::create_dir(&hooks).unwrap();
    let previous = pg_worker_core::writer_publish::PREVIOUS_MANAGED_HOOK_VERSION;
    fs::write(hooks.join(".managed-version"), previous).unwrap();
    for hook in ["pre-push", "commit-msg"] {
        write_ready_executable(
            hooks.join(hook),
            format!("#!/bin/sh\n# {previous}\nexit 89\n"),
        );
    }
    let config = |checkout: &Path, args: &[&str]| -> Output {
        command(checkout).args(args).output().unwrap()
    };
    assert!(
        config(&source, &["config", "extensions.worktreeConfig", "true"])
            .status
            .success()
    );
    assert!(config(
        &checkout,
        &[
            "config",
            "--worktree",
            "core.hooksPath",
            hooks.to_str().unwrap()
        ]
    )
    .status
    .success());

    let mut child = Command::new(std::env::current_exe().unwrap());
    configure(&mut child, &fixture.root);
    configure_publication_build(&mut child, &fixture.root.join("target"), &fixture.root);
    let cargo_home = fixture.root.join("cargo-home");
    let output = child
        .current_dir(&checkout)
        .args([
            "--exact",
            "landing_hook_requirement_upgrades_an_existing_managed_clone_before_push",
        ])
        .env(CHILD, &fixture.registry)
        .env("PG_PUBLICATION_FIXTURE_CHILD", "1")
        .env("CARGO_HOME", &cargo_home)
        .env(
            "PATH",
            std::env::join_paths([cargo_home.join("bin"), "/usr/bin".into(), "/bin".into()])
                .unwrap(),
        )
        .env("GIT_ALLOW_PROTOCOL", "file")
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
    let current = config(&checkout, &["rev-parse", "--git-path", "hooks"]);
    assert!(current.status.success());
    assert_ne!(
        String::from_utf8_lossy(&current.stdout).trim_end(),
        hooks.to_str().unwrap()
    );
    assert_eq!(
        config(&source, &["config", "--get", "core.hooksPath"])
            .status
            .code(),
        Some(1)
    );
    let pushed = fixture.push(&checkout, "ordinary content\n", "landing-upgrade");
    assert!(pushed.status.success(), "{pushed:?}");
    assert!(fixture.published("landing-upgrade"));
}
