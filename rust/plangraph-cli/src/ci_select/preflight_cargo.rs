//! Bind and supervise the Cargo children owned by a preflight.
use pg_worker_core::{
    cargo_build_target,
    cargo_cache::{self, ExclusiveLease},
    run::record::new_run_id,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    io,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use super::{policy_key, preflight_disk, preflight_session::Environment};

pub(super) const BINDING: &str = "PLANGRAPH_PREFLIGHT_BINDING";
const RETRY: Duration = Duration::from_millis(100);

#[derive(Deserialize)]
pub(super) struct BindRequest {
    pub(super) root: PathBuf,
    pub(super) base: String,
    pub(super) head: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Binding {
    root: PathBuf,
    base: String,
    head: String,
    source: Option<(String, String)>,
    checkout: String,
    stage: PathBuf,
}

impl Binding {
    /// Read refs directly so a compiler does not depend on the test tool's PATH.
    pub(super) fn resolve(input: BindRequest, stage: PathBuf) -> Result<Self, String> {
        let root = input
            .root
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let repo = repository(&root)?;
        let spec = revision(&repo, &input.head)?;
        let head = spec
            .single()
            .ok_or("preflight head must identify one commit")?
            .to_string();
        let source = spec
            .into_references()
            .0
            .map(|mut reference| {
                let name = reference.name().as_bstr().to_string();
                reference
                    .peel_to_commit()
                    .map(|tip| (name, tip.id.to_string()))
            })
            .transpose()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            base: commit(&repo, &input.base)?,
            head,
            checkout: commit(&repo, "HEAD")?,
            root,
            source,
            stage,
        })
    }
}

/// Open the admitted repository independently of a pre-push hook's Git environment.
fn repository(root: &Path) -> Result<gix::Repository, String> {
    gix::open_opts(root, gix::open::Options::isolated()).map_err(|error| error.to_string())
}

/// Resolve a single commit revision, including annotated tags and relative expressions.
fn revision<'a>(repo: &'a gix::Repository, input: &str) -> Result<gix::revision::Spec<'a>, String> {
    let expr = format!("{input}^{{commit}}");
    repo.rev_parse(expr.as_str())
        .map_err(|error| format!("preflight could not resolve {input}: {error}"))
}

/// Read the commit ID used for a revision comparison.
fn commit(repo: &gix::Repository, input: &str) -> Result<String, String> {
    revision(repo, input)?
        .single()
        .map(|id| id.to_string())
        .ok_or_else(|| format!("preflight revision {input} must identify one commit"))
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    PolicyBuild,
    TrainCliBuild,
    Rust,
}

impl Step {
    /// Select the executable to stage for build steps that feed another check.
    fn executable(self) -> Option<&'static str> {
        match self {
            Self::PolicyBuild => Some("pg-policy"),
            Self::TrainCliBuild => Some("plangraph"),
            Self::Rust => None,
        }
    }
}

#[derive(Deserialize)]
struct Request {
    command: Vec<String>,
    cwd: PathBuf,
    env: Environment,
}

struct Admission {
    binding: Binding,
    request: Request,
    step: Step,
    request_id: String,
    target_id: String,
    target_class: &'static str,
    pid: Option<u32>,
    exit: Option<(u64, Option<i32>)>,
    parent: u32,
}

type Outcome = (&'static str, i32, String, Option<PathBuf>);

impl Request {
    /// Preserve the caller's explicit environment without mutating the preflight process.
    fn process(&self) -> Command {
        let mut command = Command::new(&self.command[0]);
        command
            .env_clear()
            .envs(&self.env)
            .args(&self.command[1..])
            .current_dir(&self.cwd);
        command
    }
}

/// Bind a compiler request to the same physical path used by target cleanup.
fn admit(request: Request, step: Step) -> Outcome {
    match prepare(request, step) {
        Ok((mut admission, target, pin)) => {
            let outcome = match platform::install() {
                Ok(()) => admission.execute(&target, &pin),
                Err(error) => failure("admission_failed", error),
            };
            admission.emit("terminal", outcome.0, admission.pid);
            outcome
        }
        Err(error) => failure("admission_failed", error),
    }
}

/// Read the session and mount pin supplied by the preflight launcher.
fn prepare(
    request: Request,
    step: Step,
) -> Result<(Admission, PathBuf, cargo_build_target::Placement), String> {
    if !matches!(request.command.as_slice(), [cargo, command, ..]
        if cargo == "cargo" && matches!(command.as_str(), "build" | "check" | "clippy" | "test" | "nextest"))
    {
        return Err("preflight-cargo requires a compiling Cargo command".into());
    }
    let binding = request
        .env
        .get(BINDING)
        .ok_or("preflight Cargo session unavailable")?;
    let binding: Result<Binding, String> =
        serde_json::from_str(binding).map_err(|error| error.to_string())?;
    let binding = binding?;
    let pin: cargo_build_target::Placement = serde_json::from_str(
        request
            .env
            .get(cargo_build_target::PIN_ENV)
            .ok_or("preflight-cargo requires admitted Cargo placement")?,
    )
    .map_err(|error| error.to_string())?;
    let selected = match step {
        Step::PolicyBuild => pin.primary.clone(),
        _ => request
            .env
            .get("CARGO_TARGET_DIR")
            .map_or_else(|| pin.primary.clone(), PathBuf::from),
    };
    let target = cargo_cache::physical_target(&selected).map_err(|error| error.to_string())?;
    let lock = cargo_cache::lease_lock_path(&target).map_err(|error| error.to_string())?;
    let target_id = format!("{:x}", Sha256::digest(physical_name(&lock)));
    let target_class = match step {
        Step::PolicyBuild => "policy",
        _ if cargo_cache::physical_target(&pin.primary)
            .is_ok_and(|primary| physical_name(&target) == physical_name(&primary)) =>
        {
            "shared"
        }
        _ => "private",
    };
    Ok((
        Admission {
            binding,
            request,
            step,
            request_id: new_run_id(),
            target_id,
            target_class,
            pid: None,
            exit: None,
            parent: platform::parent(),
        },
        target,
        pin,
    ))
}

/// Use an identical spelling for aliases of the same Windows lease file.
fn physical_name(path: &Path) -> Vec<u8> {
    if cfg!(windows) {
        path.to_string_lossy().to_lowercase().into_bytes()
    } else {
        path.as_os_str().as_encoded_bytes().to_vec()
    }
}

impl Admission {
    /// Keep stdout reserved for command output and flush every lifecycle row.
    fn emit(&self, phase: &str, reason: &str, pid: Option<u32>) {
        let row = json!({
            "version": 1, "request_id": self.request_id, "base": self.binding.base,
            "head": self.binding.head, "target_id": self.target_id, "target_class": self.target_class,
            "step": self.step, "phase": phase, "reason": reason, "at_ns": platform::now(),
            "pid": pid, "child_exit_ns": self.exit.map(|exit| exit.0),
            "exit_code": self.exit.and_then(|exit| exit.1),
        });
        let mut stderr = io::stderr().lock();
        let _ = writeln!(stderr, "PREFLIGHT_LEASE {row}");
        let _ = stderr.flush();
    }

    /// Check that the checkout and the requested source ref still identify the admitted inputs.
    fn stop_reason(&self) -> Option<&'static str> {
        if platform::cancelled(self.parent) {
            return Some("cancelled");
        }
        let binding = &self.binding;
        let Ok(repo) = repository(&binding.root) else {
            return Some("stale_head");
        };
        let matches = |revision, expected: &str| {
            commit(&repo, revision).is_ok_and(|actual| actual == expected)
        };
        let current = matches("HEAD", &binding.checkout)
            && binding
                .source
                .as_ref()
                .is_none_or(|(source, tip)| matches(source, tip));
        (!current).then_some("stale_head")
    }

    /// Wait for exclusive ownership without holding a lease between retries.
    fn acquire(
        &self,
        target: &Path,
        pin: &cargo_build_target::Placement,
    ) -> Result<ExclusiveLease, Outcome> {
        let limit = match self.step {
            Step::TrainCliBuild => Duration::from_secs(600),
            _ => Duration::from_secs(5),
        };
        let end = Instant::now() + limit;
        let mut waiting = false;
        loop {
            if let Some(reason) = self.stop_reason() {
                return Err(failure(reason, "Cargo admission stopped"));
            }
            if waiting && Instant::now() >= end {
                return Err(failure(
                    "lease_timeout",
                    "cargo lease unavailable: target busy",
                ));
            }
            match cargo_cache::try_preflight_lease(target, pin) {
                Ok(Some(lease)) => return Ok(lease),
                Ok(None) => (),
                Err(error) => {
                    return Err(failure(
                        "admission_failed",
                        format!("cargo lease unavailable: {error}"),
                    ));
                }
            }
            if !waiting {
                self.emit("wait", "target_busy", None);
                waiting = true;
            }
            thread::sleep(RETRY.min(end.saturating_duration_since(Instant::now())));
        }
    }

    /// Keep the cleanup lease through the child and any executable staging.
    fn execute(&mut self, target: &Path, pin: &cargo_build_target::Placement) -> Outcome {
        let _lease = match self.acquire(target, pin) {
            Ok(lease) => lease,
            Err(outcome) => return outcome,
        };
        if let Err(error) = preflight_disk::check(&self.binding.root, pin, &self.request.env) {
            return failure("admission_failed", error);
        }
        let mut command = self.request.process();
        let keydir = if matches!(self.step, Step::PolicyBuild) {
            match policy_key::target(&self.binding.root, target) {
                Ok(path) => {
                    command
                        .env("CARGO_TARGET_DIR", &path)
                        .env("CARGO_BUILD_BUILD_DIR", &path);
                    Some(path)
                }
                Err(error) => return failure("admission_failed", error),
            }
        } else {
            None
        };
        let (reason, code, mut text, binary) = self.compile(command, keydir.as_deref(), pin);
        if let Err(error) = preflight_disk::check(&self.binding.root, pin, &self.request.env) {
            text.push_str(&format!("{error}\n"));
            return ("admission_failed", 1, text, None);
        }
        (reason, code, text, binary)
    }
}

/// Return a red admission with its diagnostic.
fn failure(reason: &'static str, error: impl std::fmt::Display) -> Outcome {
    (reason, 1, format!("{error}\n"), None)
}

#[path = "preflight_cargo_platform.rs"]
mod platform;

#[path = "preflight_cargo_child.rs"]
mod child;

#[path = "preflight_cargo_commands.rs"]
mod commands;
pub(super) use commands::{process, train};
