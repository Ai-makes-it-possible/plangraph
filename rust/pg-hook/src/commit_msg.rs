//! Git entry point. Trailer block parsing and value policy live in ci_commit_gate.py.
mod hook_result;
#[path = "managed_git_hooks.rs"]
mod managed_hooks;
mod writer_commit;
#[path = "writer_message.rs"]
mod writer_message;
#[path = "writer_verbose.rs"]
mod writer_verbose;
use pg_worker_core::writer_publish::{WRITER_MODEL, WRITER_RUN_ID};
use writer_message::{add_writer, clean_message, validate_message};

use std::io::Write;
use std::path::Path;
use std::process::{Command, ExitCode};

const GATE_SNAPSHOT: &str = ".commit-msg-gate";
const TRAILER_POLICY_ERROR: &str = "cannot read commit trailer policy";
const WORKTREE_CONFIG_ERROR: &str = "cannot configure worktree Git hooks";

/// Recognize managed binaries by strings used by the installer and writer gate.
fn should_install_pre_commit(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            let contents = std::fs::read(path)?;
            Ok(contents.contains(&0)
                && [writer_commit::ITEMS, WORKTREE_CONFIG_ERROR]
                    .iter()
                    .all(|marker| {
                        contents
                            .windows(marker.len())
                            .any(|window| window == marker.as_bytes())
                    }))
        }
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

/// Install or refresh the managed hooks for one worktree and preserve custom pre-commit hooks.
fn install(root: &Path) -> Result<i32, Box<dyn std::error::Error>> {
    let root = root.canonicalize()?;
    let hooks = root.join("tools/hooks");
    if !root.join("tools/ci_commit_gate.py").is_file() {
        return Err("checkout has no commit gate".into());
    }
    pg_worker_core::run::record_io::atomic_write_private(
        &hooks.join(GATE_SNAPSHOT),
        &std::fs::read(root.join("tools/ci_commit_gate.py"))?,
    )?;
    let executable = std::env::current_exe()?;
    let destination = hooks.join("commit-msg");
    let pre_commit = hooks.join("pre-commit");
    let install_pre_commit = should_install_pre_commit(&pre_commit)?;
    if destination.canonicalize().ok().as_ref() != Some(&executable) {
        std::fs::copy(&executable, &destination)?;
    }
    let permissions = std::fs::metadata(&executable)?.permissions();
    std::fs::set_permissions(&destination, permissions.clone())?;
    if install_pre_commit && pre_commit.canonicalize().ok().as_ref() != Some(&executable) {
        std::fs::copy(&executable, &pre_commit)?;
        std::fs::set_permissions(&pre_commit, permissions)?;
    }
    for args in [
        vec!["config", "extensions.worktreeConfig", "true"],
        vec!["config", "--worktree", "core.hooksPath", "tools/hooks"],
    ] {
        if !Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .status()?
            .success()
        {
            return Err(WORKTREE_CONFIG_ERROR.into());
        }
    }
    println!("Git hooks installed: {}", hooks.display());
    Ok(0)
}

fn config_value(key: &str) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let output = Command::new("git")
        .args(["config", "--get", key])
        .output()?;
    match output.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8(output.stdout)?.trim_end().to_owned(),
        )),
        Some(1) => Ok(None),
        _ => Err(format!("cannot read {key}").into()),
    }
}

/// Apply staged checks or validate the commit message, depending on the hook invocation.
fn run() -> Result<i32, Box<dyn std::error::Error>> {
    if managed_hooks::invoked_as("pre-push") {
        return managed_hooks::push();
    }
    if managed_hooks::invoked_as("pre-commit") {
        if std::env::var_os(writer_commit::ITEMS).is_some() {
            writer_commit::staged_whitespace()?;
        }
        writer_commit::staged_public_scrub()?;
        return Ok(0);
    }
    let message = std::env::args_os().nth(1).ok_or("missing message file")?;
    if message == "--managed-version" {
        println!("{}", pg_worker_core::writer_publish::MANAGED_HOOK_VERSION);
        return Ok(0);
    }
    if message == "--install-managed" {
        let root = std::env::args_os().nth(2).ok_or("missing checkout path")?;
        return managed_hooks::install(Path::new(&root));
    }
    if message == "--install" {
        let root = std::env::args_os().nth(2).ok_or("missing checkout path")?;
        return install(Path::new(&root));
    }
    let root = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()?;
    if !root.status.success() {
        return Err("cannot locate checkout".into());
    }
    let root = Path::new(std::str::from_utf8(&root.stdout)?.trim_end());
    managed_hooks::custom_commit()?;
    // MERGE_HEAD is worktree-specific. Git also invokes commit-msg for merges.
    let merge = Command::new("git")
        .args(["rev-parse", "--verify", "-q", "MERGE_HEAD"])
        .output()?;
    let writer = writer_identity()?;
    if merge.status.success() && writer.is_none() {
        writer_commit::check_staged_docs(root)?;
        return Ok(0);
    }
    if !merge.status.success() && merge.status.code() != Some(1) {
        return Err("cannot inspect merge state".into());
    }
    // Install snapshots the single validator source so a branch switch cannot
    // replace the installed binary's protocol with a pre-feature gate.
    let executable = std::env::current_exe()?;
    let snapshot = executable.with_file_name(GATE_SNAPSHOT);
    let gate_script = if snapshot.is_file() {
        snapshot
    } else {
        executable
            .parent()
            .and_then(|p| p.parent())
            .ok_or("cannot locate installed validator")?
            .join("ci_commit_gate.py")
    };
    // Validate Git's effective message before publishing any managed edit.
    let raw = std::fs::read(&message)?;
    let mut cleaned = clean_message(&raw, writer.is_some())?;
    let (mut block, mut violations) = validate_message(&gate_script, &cleaned.bytes)?;
    let mut proposed = None;
    if let Some(writer) = writer {
        let (_, identity_violations) = validate_message(&gate_script, writer.as_bytes())?;
        if !identity_violations.is_empty() {
            return Err(format!(
                "invalid managed writer attribution: {}",
                identity_violations.join(", ")
            )
            .into());
        }
        violations.retain(|error| error != "missing Writer trailer");
        if violations.is_empty() {
            let rewritten = add_writer(
                &raw,
                cleaned.cut,
                cleaned.comment.as_deref(),
                block.len(),
                &writer,
            )?;
            cleaned = clean_message(&rewritten, true)?;
            (block, violations) = validate_message(&gate_script, &cleaned.bytes)?;
            proposed = Some(rewritten);
        }
    }
    for violation in &violations {
        eprintln!("commit-msg: {violation}");
    }
    if !violations.is_empty() {
        hook_result::record_hook_result(Some(&violations.join("\n")))?;
        return Ok(1);
    }
    if let Some(allowed) =
        std::env::var_os(writer_commit::ITEMS).filter(|_| !merge.status.success())
    {
        let allowed = allowed.to_str().ok_or("invalid writer item list")?;
        writer_commit::check(root, &gate_script, &cleaned.bytes, &block, allowed)?;
    } else {
        writer_commit::check_staged_docs(root)?;
    }
    if let Some(proposed) = proposed {
        let path = Path::new(&message);
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let permissions = std::fs::metadata(path)?.permissions();
        let mut edit = tempfile::NamedTempFile::new_in(parent)?;
        edit.as_file().set_permissions(permissions)?;
        edit.write_all(&proposed)?;
        edit.persist(path)?;
    }
    hook_result::record_hook_result(None)?;
    Ok(0)
}

/// Read the launcher-owned model and supervisor run ID together.
fn writer_identity() -> Result<Option<String>, Box<dyn std::error::Error>> {
    let (model, run) = match (
        std::env::var_os(WRITER_MODEL),
        std::env::var_os(WRITER_RUN_ID),
    ) {
        (None, None) => return Ok(None),
        (Some(model), Some(run)) => (model, run),
        _ => return Err("managed writer identity requires both model and run ID".into()),
    };
    let model = model
        .to_str()
        .filter(|model| pg_worker_core::writer_publish::valid_writer_model(model))
        .ok_or("invalid managed writer model")?;
    let run = run
        .to_str()
        .filter(|run| pg_worker_core::run::record::valid_run_id(run))
        .ok_or("invalid managed writer run ID")?;
    Ok(Some(format!("Writer: {model} {run}")))
}

fn main() -> ExitCode {
    let pre_push = managed_hooks::invoked_as("pre-push");
    match run() {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) if pre_push => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Ok(_) => ExitCode::FAILURE,
        Err(error) => {
            let hook = if pre_push {
                "pre-push"
            } else if managed_hooks::invoked_as("pre-commit") {
                "pre-commit"
            } else {
                "commit-msg"
            };
            eprintln!("{hook}: {error}");
            if !pre_push {
                if let Err(save) = hook_result::record_hook_result(Some(&error.to_string())) {
                    eprintln!("{hook}: could not save refusal: {save}");
                }
            }
            ExitCode::FAILURE
        }
    }
}
