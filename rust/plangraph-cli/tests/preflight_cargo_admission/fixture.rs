//! Disposable checkout and subprocess controls for the preflight CLI tests.
use super::test_python;
use pg_worker_core::{executable_test_support, git_test_support};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::symlink, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

pub(super) struct Fixture {
    pub(super) dir: tempfile::TempDir,
    pub(super) base: String,
    pub(super) head: String,
}

impl Fixture {
    /// Create a repository with stub tool checks and a barrier-controlled Cargo.
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for subdir in ["bin", "rust", "tools/checks/split"] {
            fs::create_dir_all(root.join(subdir)).unwrap();
        }
        executable_test_support::write_executable(
            root.join("tools/preflight.py"),
            fs::read(checkout.join("tools/preflight.py")).unwrap(),
        );
        symlink(
            checkout.join("tools/pgtest.py"),
            root.join("tools/pgtest.py"),
        )
        .unwrap();
        symlink(checkout.join("src"), root.join("src")).unwrap();
        for tool in [
            "split/scrub_check.py",
            "check_file_size.py",
            "check_changelog_docs.py",
            "ci_commit_gate.py",
            "skill-rules.py",
            "affected_tests.py",
        ] {
            fs::write(root.join("tools/checks").join(tool), "").unwrap();
        }
        executable_test_support::write_executable(
            root.join("tools/checks/check_new_code_lang.py"),
            fs::read(checkout.join("tools/check_new_code_lang.py")).unwrap(),
        );
        script(
            &root.join("bin/pg-spawnd"),
            r#"
if [ "$2" = build-target ]; then
    printf '%s\n' "$FIXTURE_PLACEMENT"
fi
"#,
        );
        script(
            &root.join("bin/cargo"),
            r#"
case "$1" in
    fmt) exit 0 ;;
    build|clippy|test|nextest) ;;
    *) exit 99 ;;
esac
printf '%s\n' "$$" >> "$FIXTURE_ROOT/$FIXTURE_REQUEST.children"
if [ -n "${FIXTURE_TRACE:-}" ]; then
    printf '%s|%s|%s|%s|%s\n' "$*" "$CARGO_TARGET_DIR" "${CARGO_INCREMENTAL:-}" "${CARGO_BUILD_JOBS:-}" "${RUSTUP_TOOLCHAIN:-}" >> "$FIXTURE_TRACE"
fi
if [ "$FIXTURE_BLOCK" = clippy ] && [ "$1" = clippy ]; then
    sleep 30 &
    compiler_child=$!
    printf '%s\n' "$compiler_child" > "$FIXTURE_ROOT/$FIXTURE_REQUEST.grandchild"
    wait "$compiler_child"
fi
if [ "$FIXTURE_BLOCK" = "$1" ] || { [ "$FIXTURE_BLOCK" = stage ] && [ "$1" = build ]; }; then
    while [ ! -f "$FIXTURE_ROOT/$FIXTURE_REQUEST.release" ]; do sleep 0.02; done
fi
if [ "$1" = build ]; then
    if [ "$FIXTURE_BLOCK" = missing ]; then
        exit 0
    fi
    case " $* " in
        *" --bin plangraph "*) name=plangraph ;;
        *) name=pg-policy ;;
    esac
    artifact="$CARGO_TARGET_DIR/debug/$name"
    if [ "$FIXTURE_BLOCK" != stage ]; then
        mkdir -p "$(dirname "$artifact")"
        printf '#!/bin/sh\n[ "$FIXTURE_REQUEST" = "%s" ]\n' "$FIXTURE_REQUEST" > "$artifact"
        chmod +x "$artifact"
    fi
    if [ "$FIXTURE_BLOCK" = cap ]; then
        dd if=/dev/zero of="$CARGO_TARGET_DIR/cache-growth" bs=1048576 count=2 2>/dev/null
    fi
    printf '{"reason":"compiler-artifact","target":{"name":"%s","kind":["bin"]},"executable":"%s"}\n' "$name" "$artifact"
    if [ "$FIXTURE_BLOCK" = artifact-first ]; then
        trap 'touch "$FIXTURE_ROOT/$FIXTURE_REQUEST.terminated"; sleep 0.16; exit 42' TERM
        touch "$FIXTURE_ROOT/$FIXTURE_REQUEST.artifact"
        while :; do sleep 1; done
    fi
fi
"#,
        );
        git(root, &["init", "-qb", "main"]);
        git(root, &["commit", "--allow-empty", "-qm", "base"]);
        let base = git(root, &["rev-parse", "HEAD"]);
        fs::write(
            root.join("rust/Cargo.toml"),
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n[workspace]\nmembers = []\n",
        )
        .unwrap();
        git(root, &["add", "rust/Cargo.toml"]);
        git(root, &["commit", "-qm", "head"]);
        let head = git(root, &["rev-parse", "HEAD"]);
        Self { dir, base, head }
    }

    /// Start the real CLI with an independently movable candidate ref.
    pub(super) fn start(&self, name: &str, block: &str, revision: &str) -> Run {
        self.start_mode(name, block, revision, true)
    }

    /// Select lane or local mode while retaining the same target and fixture controls.
    pub(super) fn start_mode(&self, name: &str, block: &str, revision: &str, lane: bool) -> Run {
        self.start_configured(name, block, revision, lane, |_| {})
    }

    /// Add fixture-specific environment before launching the production preflight entry.
    pub(super) fn start_configured(
        &self,
        name: &str,
        block: &str,
        revision: &str,
        lane: bool,
        configure: impl FnOnce(&mut Command),
    ) -> Run {
        let root = self.dir.path();
        let target = self.target();
        let mut command = test_python::command();
        let path = command
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .unwrap()
            .1
            .unwrap();
        let path = env::join_paths(std::iter::once(root.join("bin")).chain(env::split_paths(path)))
            .unwrap();
        let interpreter = command.get_program().to_owned();
        command
            .current_dir(root)
            .process_group(0)
            .arg(root.join("tools/preflight.py"))
            .args(["--base", &self.base, "--head", revision, "--fail-fast"])
            .args(lane.then_some("--lane"))
            .env("HOME", root)
            .env("PATH", path)
            .env("PREFLIGHT_PYTHON", interpreter)
            .env("PREFLIGHT_TOOLS_DIR", root.join("tools/checks"))
            .env("PLANGRAPH_CI_BIN", env!("CARGO_BIN_EXE_plangraph"))
            .env("PLANGRAPH_CARGO_TARGET_DIR", &target)
            .env("FIXTURE_ROOT", root)
            .env("FIXTURE_REQUEST", name)
            .env("FIXTURE_BLOCK", block)
            .env(
                "FIXTURE_PLACEMENT",
                json!({"schema": 1, "primary": target, "mount": null,
                "device": null, "inode": null, "samples": null, "skipped": [],
                "free_bytes": null, "total_bytes": null})
                .to_string(),
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure(&mut command);
        Run::capture(command.spawn().unwrap())
    }

    /// Send a protocol request directly to the CLI with the fixture's Cargo on PATH.
    pub(super) fn native(&self, args: &[&str], input: impl FnOnce(Value) -> Value) -> Run {
        self.native_configured(args, |_| {}, input)
    }

    pub(super) fn native_configured(
        &self,
        args: &[&str],
        configure: impl FnOnce(&mut Command),
        input: impl FnOnce(Value) -> Value,
    ) -> Run {
        let root = self.dir.path();
        let path = env::join_paths(
            std::iter::once(root.join("bin"))
                .chain(env::split_paths(&env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .args(["ci"])
            .args(args)
            .current_dir(root)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure(&mut command);
        let mut child = command.spawn().unwrap();
        let environment = json!({"PATH": path.to_string_lossy(), "HOME": root,
            "PLANGRAPH_CARGO_TARGET_DIR": self.target(), "FIXTURE_ROOT": root,
            "FIXTURE_REQUEST": "native", "FIXTURE_BLOCK": "clippy"});
        write!(child.stdin.take().unwrap(), "{}", input(environment)).unwrap();
        Run::capture(child)
    }

    /// Move the named ref to the requested commit.
    pub(super) fn point(&self, name: &str, commit: &str) {
        git(
            self.dir.path(),
            &["update-ref", &format!("refs/heads/{name}"), commit],
        );
    }

    /// Locate the shared target whose cleanup lease the real CLI uses.
    pub(super) fn target(&self) -> PathBuf {
        self.dir.path().join("cargo-target")
    }

    /// Ask the production cache-key resolver where this checkout's policy artifact belongs.
    pub(super) fn cached_policy(&self) -> PathBuf {
        let (_, _, output) = self
            .native(
                &["data", "policy-target"],
                |_| json!({"root": self.dir.path(), "target": self.target()}),
            )
            .finish();
        serde_json::from_str::<PathBuf>(&output)
            .unwrap()
            .join("debug/pg-policy")
    }

    /// Let the compiler attempt exit normally.
    pub(super) fn release(&self, name: &str) {
        fs::write(self.dir.path().join(format!("{name}.release")), "").unwrap();
    }
}

impl Run {
    fn capture(mut child: Child) -> Self {
        let stderr = child.stderr.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, rows) = mpsc::channel();
        let diagnostics = thread::spawn(move || {
            let mut text = String::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(json) = line.strip_prefix("PREFLIGHT_LEASE ") {
                    let _ = sender.send(serde_json::from_str::<Value>(json).unwrap());
                }
                text.push_str(&line);
                text.push('\n');
            }
            text
        });
        let output = thread::spawn(move || std::io::read_to_string(stdout).unwrap());
        Run {
            child,
            rows,
            diagnostics: Some(diagnostics),
            output: Some(output),
        }
    }
}

/// Install a fixture executable.
pub(super) fn script(path: &Path, body: &str) {
    executable_test_support::write_executable(path, format!("#!/bin/sh\nset -eu\n{body}"));
}

/// Run a fixture Git command with production hooks isolated.
fn git(root: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(root).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

pub(super) struct Run {
    child: Child,
    pub(super) rows: Receiver<Value>,
    diagnostics: Option<thread::JoinHandle<String>>,
    output: Option<thread::JoinHandle<String>>,
}

impl Run {
    /// Read the next live receipt before allowing the fixture to continue.
    pub(super) fn row(&self, phase: &str, reason: &str) -> Value {
        self.row_within(phase, reason, Duration::from_secs(12))
    }

    /// Read a receipt before the given fixture deadline.
    pub(super) fn row_within(&self, phase: &str, reason: &str, bound: Duration) -> Value {
        let row = self
            .rows
            .recv_timeout(bound)
            .unwrap_or_else(|err| panic!("expected {phase}/{reason}: {err}"));
        assert_eq!(row["version"], 1, "{row}");
        assert_eq!(row["phase"], phase, "{row}");
        assert_eq!(row["reason"], reason, "{row}");
        row
    }

    /// Reap the CLI and retain its diagnostics for assertions on its result.
    pub(super) fn finish(mut self) -> (ExitStatus, Vec<Value>, String) {
        let status = self.child.wait().unwrap();
        let mut detail = self.output.take().unwrap().join().unwrap();
        detail.push_str(&self.diagnostics.take().unwrap().join().unwrap());
        (status, self.rows.try_iter().collect(), detail)
    }
}

impl Drop for Run {
    /// Stop lingering fixture processes when an assertion fails.
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            // SAFETY: the unreaped child owns its fixture process-group ID.
            unsafe { libc::kill(-(self.child.id() as i32), libc::SIGTERM) };
            let _ = self.child.wait();
        }
    }
}
