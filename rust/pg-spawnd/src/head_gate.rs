//! Shared seconds-fast validation of an exact, completed writer head.
use pg_worker_core::writer_publish::{
    policy_lease, CheckRunner, Policy, GATE_COMMAND_LIMIT, WRITER_GATES_REMOTE,
};
pub use pg_worker_core::writer_publish::{Checks, Lease};
use serde_json::{json, Value};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

/// The inputs pinned by the writer's run record.
pub struct Gate<'a> {
    pub cwd: &'a Path,
    pub base: &'a str,
    pub head: &'a str,
    pub keys: &'a [String],
    pub words: Option<&'a Path>,
}

/// The done gates of a writer head, listed once by the checkout that tracks them.
pub const WRITER_GATES: &str = "rust/plangraph-cli/src/writer_gates.rs";

#[cfg(all(test, unix))]
#[path = "head_gate_runner_tests.rs"]
mod runner_tests;

#[cfg(test)]
#[test]
fn batch_fix_head_gate_refuses_removed_tracked_script() {
    let directory = tempfile::tempdir().unwrap();
    let cwd = directory.path();
    let fixture_git = |args: &[&str]| {
        assert!(pg_worker_core::git_test_support::command(cwd)
            .args(args)
            .status()
            .unwrap()
            .success());
    };
    fixture_git(&["init", "-q"]);
    std::fs::create_dir(cwd.join("tools")).unwrap();
    let script = cwd.join("tools/check_file_size.py");
    std::fs::write(&script, "").unwrap();
    fixture_git(&["add", "."]);
    fixture_git(&["commit", "-qm", "base"]);
    let base = git(cwd, &["rev-parse", "HEAD"]).unwrap();
    for delete in [false, true] {
        std::fs::remove_file(&script).unwrap();
        if delete {
            fixture_git(&["commit", "-qam", "remove gate"]);
        }
        let head = git(cwd, &["rev-parse", "HEAD"]).unwrap();
        let result = run(&Gate {
            cwd,
            base: &base,
            head: &head,
            keys: &[],
            words: None,
        });
        assert!(result.unwrap_err().contains("check_file_size.py"));
        if !delete {
            std::fs::write(&script, "").unwrap();
        }
    }
}

/// Return the configured private vocabulary on hosts that have one.
pub fn scrub_words() -> Option<PathBuf> {
    pg_worker_core::writer_publish::default_scrub_words(std::env::home_dir().as_deref())
        .filter(|path| path.is_file())
}

/// Construct a git process independent of the launcher's current directory or Git environment.
pub fn git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let out = pg_worker_core::workspace_resolver::git_command(cwd)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Validate the head with the local launch environment.
pub fn run(gate: &Gate<'_>) -> Result<Checks, String> {
    run_with(
        gate,
        |program| Command::new(program),
        |command| policy_lease(gate.cwd, command),
    )
}

/// Validate the same gate set using the native writer's pinned command environment and lease.
pub fn run_with(
    gate: &Gate<'_>,
    command: impl Fn(&str) -> Command,
    prepare_policy: impl Fn(&mut Command) -> Result<Lease, String>,
) -> Result<Checks, String> {
    // Set per command: recovery runs this gate inside the daemon, which keeps its own priority.
    let command = |program: &str| {
        let mut command = command(program);
        pg_worker_core::priority::apply(&mut command, pg_worker_core::priority::Class::BUILD);
        command
    };
    if gate.base.starts_with('-') {
        return Err("base must be a commit or ref".into());
    }
    git(
        gate.cwd,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{}^{{commit}}", gate.base),
        ],
    )?;
    if git(gate.cwd, &["rev-parse", "HEAD"])? != gate.head {
        return Err(format!("worktree is not at {}", gate.head));
    }
    check_item_trailers(gate)?;
    let range = |extra: &[&str]| -> Vec<String> {
        extra
            .iter()
            .copied()
            .chain(["--base", gate.base, "--head", gate.head])
            .map(str::to_owned)
            .collect()
    };
    let diff_range = format!("{}...{}", gate.base, gate.head);
    let diff = command("git")
        .current_dir(gate.cwd)
        .args(["diff", "--check", &diff_range, "--"])
        .output()
        .map_err(|e| e.to_string())?;
    if !diff.status.success() {
        let stdout = String::from_utf8_lossy(&diff.stdout);
        let diagnostics = stdout
            .lines()
            .filter(|line| !line.starts_with('+'))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!(
            "diff-check: {diagnostics}{}",
            String::from_utf8_lossy(&diff.stderr)
        ));
    }
    let mut gates = vec![
        ("check_file_size.py", vec![]),
        ("check_changelog_docs.py", vec![]),
        ("ci_commit_gate.py", range(&["check"])),
    ];
    if let Some(words) = gate.words {
        let mut args = range(&[]);
        args.extend(["--words".into(), words.to_string_lossy().into_owned()]);
        gates.push(("preflight_private_scrub.py", args));
    }
    gates.push(("check_new_code_lang.py", vec![]));
    let gate_paths: Vec<_> = gates
        .iter()
        .map(|(name, _)| format!("tools/{name}"))
        .collect();
    let tracked = |revision: &str| {
        let mut args = vec!["ls-tree", "-r", "--name-only", revision, "--"];
        args.extend(gate_paths.iter().map(String::as_str));
        args.push(WRITER_GATES);
        git(gate.cwd, &args)
    };
    let base_gates = tracked(gate.base)?;
    let head_gates = tracked(gate.head)?;
    let listed = |gates: &str, relative: &str| gates.lines().any(|path| path == relative);
    let writer_gates = listed(&head_gates, WRITER_GATES);
    if (writer_gates && !gate.cwd.join(WRITER_GATES).is_file())
        || (!writer_gates && listed(&base_gates, WRITER_GATES))
    {
        return Err(format!("{WRITER_GATES}: required gate script is missing"));
    }
    let mut runner = CheckRunner::new(gate.cwd);
    for ((name, args), relative) in gates.into_iter().zip(gate_paths) {
        let path = gate.cwd.join(&relative);
        let at_head = listed(&head_gates, &relative);
        // Foreign repositories may supply none of these gates. Once a gate is
        // tracked, its absence on the checked head or in a sparse checkout is a refusal.
        if (at_head && !path.is_file()) || (!at_head && listed(&base_gates, &relative)) {
            return Err(format!("{relative}: required gate script is missing"));
        }
        if !path.is_file() {
            continue;
        }
        let language = name == "check_new_code_lang.py";
        let docs = name == "check_changelog_docs.py";
        if language
            && !writer_gates
            && gate.cwd.join("rust/Cargo.toml").is_file()
            && !git(
                gate.cwd,
                &["diff", "--name-only", &diff_range, "--", "*.rs"],
            )?
            .is_empty()
        {
            let fmt = command("cargo")
                .current_dir(gate.cwd.join("rust"))
                .args(["fmt", "--check"])
                .output()
                .map_err(|e| e.to_string())?;
            if !fmt.status.success() {
                return Err(format!(
                    "cargo fmt --check: {}{}",
                    String::from_utf8_lossy(&fmt.stdout),
                    String::from_utf8_lossy(&fmt.stderr)
                ));
            }
        }
        let mut child = command(if cfg!(windows) { "python" } else { "python3" });
        child.arg(path).args(args).current_dir(gate.cwd);
        if docs || language {
            child
                .env("CLASS_SEARCH_BASE", gate.base)
                .env("NEWCODE_BASE", gate.base);
        }
        if docs {
            child.args(range(&[]));
        }
        let policy = match name {
            "check_changelog_docs.py" => Policy::Docs,
            "check_new_code_lang.py" => Policy::NewCode,
            _ => Policy::None,
        };
        runner.run_step(
            name,
            &mut child,
            policy,
            || command("cargo"),
            &prepare_policy,
            None,
        )?;
    }
    if writer_gates {
        let mut child = command("plangraph");
        child
            .current_dir(gate.cwd)
            .args(range(&["ci", "writer-gates"]))
            // Every native and lane push goes to `origin`.
            .env(WRITER_GATES_REMOTE, "origin");
        if let Some(words) = gate.words {
            child.env("PLANGRAPH_SCRUB_WORDS", words);
        }
        let _lease = prepare_policy(&mut child)?;
        runner.run_step(
            "writer-gates",
            &mut child,
            Policy::None,
            || command("cargo"),
            &prepare_policy,
            // A backstop above a full run: the gate limits each of its own commands.
            Some(Instant::now() + 12 * GATE_COMMAND_LIMIT),
        )?;
    }
    if git(gate.cwd, &["rev-parse", "HEAD"])? != gate.head {
        return Err("HEAD changed during head gate".into());
    }
    Ok(runner.finish())
}

/// Bind all writer-owned commits to admitted keys, excluding upstream refresh imports.
fn check_item_trailers(gate: &Gate<'_>) -> Result<(), String> {
    use pg_worker_core::writer_publish::{validate_plan_item_trailers, ItemTrailerError};

    let range = format!("{}..{}", gate.base, gate.head);
    let upstream = git(
        gate.cwd,
        &["rev-parse", "--verify", "refs/remotes/origin/main"],
    )
    .ok()
    .map(|sha| format!("^{sha}"));
    let mut args = vec![
        "-c",
        pg_worker_core::writer_publish::TRAILER_SEPARATOR_CONFIG,
        "log",
        "-z",
        "--format=%H%x00%(trailers:only,unfold)",
        &range,
    ];
    args.extend(upstream.as_deref());
    args.push("--");
    // Preserve NUL framing even when a commit has an empty trailer list.
    let log = git(gate.cwd, &args)?;
    let mut records = log.split_terminator('\0');
    while let (Some(commit), Some(trailers)) = (records.next(), records.next()) {
        if let Err(error) = validate_plan_item_trailers(trailers.lines(), gate.keys) {
            let correction = if matches!(error, ItemTrailerError::OutsideRoster(_)) {
                ". Use typed steer with add_items or correct the trailer in your unpushed commit."
            } else {
                ""
            };
            return Err(format!("commit {commit}: {error}{correction}"));
        }
    }
    Ok(())
}

/// Encode a result so both lifecycle publishers use the same diagnostic fields.
pub fn diagnostic(base: &str, head: &str, ok: bool, output: &str) -> Value {
    json!({"gate":"head-gate", "base":base, "head":head, "ok":ok, "diagnostic":output})
}

/// Check a local head from a brief file and optionally write the diagnostic to disk.
pub fn execute(args: &[String], out: &mut dyn Write) -> Result<i32, String> {
    let usage = "head-gate --worktree DIR --base REV --head SHA --brief FILE [--words FILE] [--record FILE]";
    let mut options = std::collections::BTreeMap::new();
    let (pairs, remainder) = args.as_chunks::<2>();
    for pair in pairs {
        let flag = pair[0].as_str();
        if !matches!(
            flag,
            "--worktree" | "--base" | "--head" | "--brief" | "--words" | "--record"
        ) || options.insert(flag, pair[1].as_str()).is_some()
        {
            return Err(usage.into());
        }
    }
    if !remainder.is_empty() {
        return Err(usage.into());
    }
    let required = |name| options.get(name).copied().ok_or_else(|| usage.to_owned());
    let cwd = Path::new(required("--worktree")?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let base = required("--base")?;
    let head = required("--head")?;
    let brief = std::fs::read_to_string(required("--brief")?).map_err(|e| e.to_string())?;
    let keys = crate::batch_writer_brief::typed_keys(&brief)
        .unwrap_or_else(|| Ok(crate::lane_guard::item_keys(&brief)))?;
    let words = options
        .get("--words")
        .map(PathBuf::from)
        .or_else(scrub_words);
    let result = run(&Gate {
        cwd: &cwd,
        base,
        head,
        keys: &keys,
        words: words.as_deref(),
    });
    let message = match &result {
        Ok((log, _)) => log,
        Err(error) => error,
    };
    let value = diagnostic(base, head, result.is_ok(), message);
    if let Some(record) = options.get("--record") {
        pg_worker_core::run::record_io::atomic_write_private(
            Path::new(record),
            value.to_string().as_bytes(),
        )
        .map_err(|e| e.to_string())?;
    }
    writeln!(out, "{value}").map_err(|e| e.to_string())?;
    Ok(i32::from(result.is_err()))
}

#[cfg(test)]
#[path = "head_gate_tests.rs"]
mod tests;
