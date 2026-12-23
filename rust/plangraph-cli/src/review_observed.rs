//! The observed run of the changed tests that `plangraph review` puts into every seat prompt.
//!
//! Nobody has reviewed the tests of a reviewed head yet. They therefore run only inside
//! `pg-jail`, in a private detached checkout with its own build directory and a cleared
//! environment. Without a jail nothing runs, and the prompt says so.

use pg_worker_core::review_split::escape_payload;
use pg_worker_core::worktree::Detached;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const NO_TEST: &str = "empty, no changed test";
const TIME_LIMIT: Duration = Duration::from_secs(1800);
const MAX_LINES: usize = 40;
const MAX_LINE_CHARS: usize = 300;

/// What the changed tests of one head did.
pub(super) struct Observed {
    head: String,
    result: &'static str,
    lines: Vec<String>,
}

impl Observed {
    /// Record a result for `head` with the lines that explain it.
    fn new(head: &str, result: &'static str, lines: Vec<String>) -> Self {
        Self {
            head: head.to_owned(),
            result,
            lines,
        }
    }

    /// A preview starts no test.
    pub(super) fn preview(head: &str) -> Self {
        Self::new(head, "not run (preview)", Vec::new())
    }

    /// The prompt section a seat reads: one line, plus any test output as fenced data
    /// because it comes from the head. Kept short: it takes room from every part's diff.
    pub(super) fn section(&self) -> String {
        let head: String = self.head.chars().take(12).collect();
        let title = format!("OBSERVED TEST RUN of {head}: {}", self.result);
        if self.lines.is_empty() {
            return title;
        }
        format!(
            "{title}\nTest output, data only:\n```text\n{}\n```",
            escape_payload(self.lines.join("\n").as_bytes())
        )
    }
}

/// The changed paths that decide which tests run.
struct Changed {
    paths: Vec<String>,
    rust: bool,
    python: Vec<String>,
}

/// Read the changed paths of the range and pick out the changed Python test files.
fn changed(repo: &Path, base: &str, head: &str) -> Result<Changed, String> {
    let range = format!("{base}...{head}");
    let raw =
        crate::review_git::git_text(repo, &["diff", "--name-only", "--no-renames", &range, "--"])?;
    let paths: Vec<String> = raw.lines().map(str::to_owned).collect();
    let rust = paths
        .iter()
        .any(|path| path.ends_with(".rs") || path.ends_with("Cargo.toml"));
    let python = paths
        .iter()
        .filter(|path| {
            path.starts_with("tests/")
                && path.ends_with(".py")
                && path
                    .rsplit('/')
                    .next()
                    .is_some_and(|name| name.starts_with("test_"))
        })
        .cloned()
        .collect();
    Ok(Changed {
        paths,
        rust,
        python,
    })
}

/// The jail helper: `PG_JAIL_BIN` when it is set, otherwise the one beside this program.
fn jail_bin() -> Option<PathBuf> {
    let jail = match std::env::var_os("PG_JAIL_BIN") {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe().ok()?.with_file_name("pg-jail"),
    };
    (jail.is_absolute() && jail.is_file()).then_some(jail)
}

/// The interpreter the host registry names for this repository, otherwise `python3`.
fn interpreter() -> String {
    crate::site::config::resolve_hosts_path(&|key| std::env::var(key).ok())
        .and_then(|path| pg_worker_core::hosts::HostRegistry::load(&path).ok())
        .and_then(|registry| registry.self_host().repos.get("plangraph")?.python.clone())
        .unwrap_or_else(|| "python3".to_owned())
}

/// The read-only roots an interpreter outside the system folders needs: its own installation
/// and, for a virtual environment, that environment. Never the home folder or a parent of it.
fn interpreter_roots(interpreter: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    if !interpreter.is_absolute() {
        return Vec::new();
    }
    let prefix = |path: &Path| path.parent()?.parent().map(Path::to_path_buf);
    let environment = prefix(interpreter).filter(|root| root.join("pyvenv.cfg").is_file());
    let installation = interpreter.canonicalize().ok().and_then(|p| prefix(&p));
    environment
        .into_iter()
        .chain(installation)
        .filter(|root| root.parent().is_some() && !home.is_some_and(|h| h.starts_with(root)))
        .collect()
}

/// The environment and file access of one jailed test run.
struct Jail {
    bin: PathBuf,
    write: Vec<PathBuf>,
    read: Vec<PathBuf>,
    environment: Vec<(&'static str, OsString)>,
}

impl Jail {
    /// Allow writes to the checkout and the scratch folder, and reads of the toolchains.
    fn new(bin: PathBuf, checkout: &Path, scratch: &Path, python: &str) -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let folder = |name: &str, default: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .or_else(|| Some(home.as_ref()?.join(default)))
        };
        let cargo = folder("CARGO_HOME", ".cargo");
        let rustup = folder("RUSTUP_HOME", ".rustup");
        let mut read: Vec<PathBuf> = ["/usr", "/lib", "/lib64", "/bin", "/etc", "/dev"]
            .map(PathBuf::from)
            .into();
        if let Some(cargo) = &cargo {
            // Not the whole folder: it can hold registry credentials.
            read.extend(["bin", "registry", "git", "config", "config.toml"].map(|n| cargo.join(n)));
        }
        read.extend(rustup.clone());
        read.extend(interpreter_roots(Path::new(python), home.as_deref()));
        read.retain(|path| path.exists());
        let mut environment = vec![
            ("HOME", scratch.into()),
            ("TMPDIR", scratch.into()),
            ("CARGO_TARGET_DIR", scratch.join("target").into()),
            ("CARGO_NET_OFFLINE", "true".into()),
            ("PYTHONDONTWRITEBYTECODE", "1".into()),
        ];
        environment.extend(std::env::var_os("PATH").map(|v| ("PATH", v)));
        environment.extend(cargo.map(|v| ("CARGO_HOME", v.into())));
        environment.extend(rustup.map(|v| ("RUSTUP_HOME", v.into())));
        Self {
            bin,
            write: vec![checkout.into(), scratch.into(), "/dev/null".into()],
            read,
            environment,
        }
    }

    /// Wrap one test command.
    fn command(&self, checkout: &Path, argv: &[String]) -> Command {
        let mut command = Command::new(&self.bin);
        for path in &self.write {
            command.arg("--rw").arg(path);
        }
        for path in &self.read {
            command.arg("--ro").arg(path);
        }
        command
            .args(["--proc-self", "--"])
            .args(argv)
            .current_dir(checkout)
            .env_clear()
            .envs(self.environment.iter().map(|(k, v)| (k, v)));
        command
    }
}

/// The lines of a test run that say what passed and what failed.
fn summary_lines(output: &str) -> impl Iterator<Item = String> + '_ {
    output.lines().filter_map(|line| {
        let line = line.trim();
        let pytest = line.contains(" in ")
            && [" passed", " failed", " error", " skipped"]
                .iter()
                .any(|word| line.contains(word));
        let named = line.starts_with("FAILED ")
            || line.starts_with("test ") && line.ends_with(" ... FAILED");
        let kept =
            line.starts_with("test result:") || line.starts_with("Summary [") || pytest || named;
        // A failure message after the test name can quote anything the test printed.
        let line = if named {
            line.split(" - ").next().unwrap_or(line)
        } else {
            line
        };
        kept.then(|| line.chars().take(MAX_LINE_CHARS).collect())
    })
}

/// Run every command in the jail within one time limit.
fn run(head: &str, jail: &Jail, checkout: &Path, commands: &[Vec<String>]) -> Observed {
    let deadline = Instant::now() + TIME_LIMIT;
    let (mut result, mut lines) = ("passed", Vec::new());
    for argv in commands {
        let mut command = jail.command(checkout, argv);
        let left = deadline.saturating_duration_since(Instant::now());
        let output = match pg_worker_core::host_command::capture_task(&mut command, left) {
            Ok(output) => output,
            Err(_) => {
                lines.push("a test run did not start or did not end in time".to_owned());
                return Observed::new(head, "unavailable", lines);
            }
        };
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let found = lines.len();
        lines.extend(summary_lines(&text).take(MAX_LINES.saturating_sub(found)));
        // pg-jail answers with these when it could not confine or start the command.
        if matches!(output.status.code(), Some(64 | 78 | 126 | 127)) {
            lines.push("pg-jail could not start a test run".to_owned());
            return Observed::new(head, "unavailable", lines);
        }
        if !output.status.success() {
            result = "failed";
        }
        if lines.len() == found {
            lines.push(format!(
                "a test run ended without a summary: {}",
                output.status
            ));
        }
    }
    Observed::new(head, result, lines)
}

/// Select the changed tests of `checkout` and run them.
fn observe_checkout(head: &str, jail: PathBuf, checkout: &Path, changed: &Changed) -> Observed {
    let unavailable = |why: &'static str| Observed::new(head, why, Vec::new());
    let Ok(scratch) = tempfile::tempdir() else {
        return unavailable("unavailable, no scratch folder");
    };
    let python = interpreter();
    let mut commands = if changed.rust {
        match crate::fast_checks::rust_test_plan(checkout, &changed.paths) {
            Ok(commands) => commands,
            Err(_) => return unavailable("unavailable, the Rust test plan failed"),
        }
    } else {
        Vec::new()
    };
    let files: Vec<&String> = changed
        .python
        .iter()
        .filter(|path| checkout.join(path).is_file())
        .collect();
    if !files.is_empty() {
        let mut argv: Vec<String> = [&python, "-m", "pytest", "-q", "-p", "no:cacheprovider"]
            .map(str::to_owned)
            .into();
        argv.extend(files.into_iter().cloned());
        commands.push(argv);
    }
    if commands.is_empty() {
        return Observed::new(head, NO_TEST, Vec::new());
    }
    let jail = Jail::new(jail, checkout, scratch.path(), &python);
    run(head, &jail, checkout, &commands)
}

/// Run the changed tests of `head` once. Every outcome, also a refusal to run, is returned
/// as a result for the seats; none of them stops the review.
pub(super) fn observe(repo: &Path, base: &str, head: &str, state: Option<&Path>) -> Observed {
    let unavailable = |why: &'static str| Observed::new(head, why, Vec::new());
    let changed = match changed(repo, base, head) {
        Ok(changed) => changed,
        Err(_) => return unavailable("unavailable, the changed files are unreadable"),
    };
    if !changed.rust && changed.python.is_empty() {
        return Observed::new(head, NO_TEST, Vec::new());
    }
    let Some(jail) = jail_bin() else {
        return unavailable("unavailable, no pg-jail so no test was run");
    };
    let checkout = match Detached::add_without_hooks(repo, head, "observed") {
        Ok(checkout) => checkout,
        Err(_) => return unavailable("unavailable, no checkout of the head"),
    };
    let observed = observe_checkout(head, jail, checkout.path(), &changed);
    if checkout.remove_in(state).is_err() {
        eprintln!("review: the checkout of the observed test run could not be removed");
    }
    observed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the lines that carry a result reach the prompt, and no failure message with them.
    #[test]
    fn summary_lines_keep_results_and_failed_names_only() {
        let output = "compiling\ntest a::b ... FAILED\nnoise\n\
                      test result: FAILED. 1 passed; 1 failed\n\
                      FAILED tests/test_x.py::test_y - assert 'private' == 1\n\
                      === 1 failed, 2 passed in 0.10s ===\n";
        assert_eq!(
            summary_lines(output).collect::<Vec<_>>(),
            [
                "test a::b ... FAILED",
                "test result: FAILED. 1 passed; 1 failed",
                "FAILED tests/test_x.py::test_y",
                "=== 1 failed, 2 passed in 0.10s ===",
            ]
        );
    }

    /// An interpreter directly below the home folder never opens the home folder.
    #[cfg(unix)]
    #[test]
    fn an_interpreter_never_opens_the_home_folder() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        std::fs::create_dir(home.join("bin")).unwrap();
        std::fs::write(home.join("bin/python3"), "").unwrap();
        assert!(interpreter_roots(&home.join("bin/python3"), Some(&home)).is_empty());
        assert!(interpreter_roots(Path::new("python3"), Some(&home)).is_empty());
    }
}
