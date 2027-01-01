//! Bind publication policy to a private protected-base checkout and the outgoing commit.
use super::{build_bin, build_policy, policy_lease, CheckRunner, Checks, Lease, Policy, MANIFEST};
use crate::{host_command, run::record_io, work_copies::Disposable};
use serde::{Deserialize, Serialize};
#[path = "writer_publish_cache.rs"]
mod cache;
#[path = "writer_publish_environment.rs"]
mod environment;
pub use environment::{default_scrub_words, private_remote, python_interpreter};
use environment::{protected_origin, protected_python, require_file, scrub_words};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

#[cfg(test)]
#[path = "writer_publish_tests.rs"]
mod tests;

const TRAILERS: &str = "tools/ci_commit_gate.py";
const EXEMPT: &str = "tools/ci_commit_exempt.txt";
const NEW_CODE: &str = "tools/check_new_code_lang.py";
const SCRUB: &str = "tools/split/scrub_check.py";
const LEGACY_HOOK: &str = "tools/hooks/pre-push";
const SCRUB_RULES: [&str; 2] = ["tools/split/manifest.toml", "tools/split/scrub_ci.toml"];
const MAIN: &str = "refs/remotes/origin/main";
const BUDGET: Duration = Duration::from_secs(105);
/// Time the protected checkout's status scan may take before the check is repeated instead of refused.
const STATUS_LIMIT: Duration = Duration::from_secs(20);
/// Refusal that tells the caller to repeat: the checkout was not found changed, only not read in time.
const UNCHECKED: &str =
    "protected policy could not be checked in time (timed out); retry with the managed pre-push hook";
const CI_MANIFEST: &str = "rust/plangraph-cli/Cargo.toml";
const POLICY: &str = "pg-policy";
const CI_CLI: &str = "plangraph";

/// Run Git against its real objects and outside any Git environment inherited by a hook.
pub fn publication_git(repository: &Path) -> Command {
    let mut git = crate::workspace_resolver::git_command(repository);
    git.env("GIT_NO_REPLACE_OBJECTS", "1");
    git
}

/// Resolve one full protected base for classification and preparation.
pub fn resolve_protected_base(repository: &Path) -> Result<String, String> {
    git_text(
        repository,
        &["rev-parse", "--verify", &format!("{MAIN}^{{commit}}")],
    )
    .map_err(|_| "writer publication: protected origin/main is unavailable".into())
}

/// Recognize plangraph using stable repository metadata, including older managed checkouts.
pub fn is_managed_repository(repository: &Path) -> bool {
    const SPAWNER: &str = "rust/pg-spawnd/Cargo.toml";
    if repository.join(LEGACY_HOOK).is_file() && repository.join(SPAWNER).is_file() {
        return true;
    }
    if let Ok(resolved) = git_text(
        repository,
        &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
    ) {
        if repository.join(resolved).join(".managed-version").is_file() {
            return true;
        }
    }
    git_text(
        repository,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            MAIN,
            "--",
            LEGACY_HOOK,
            SPAWNER,
        ],
    )
    .is_ok_and(|paths| {
        paths.lines().any(|path| path == LEGACY_HOOK) && paths.lines().any(|path| path == SPAWNER)
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    repository: PathBuf,
    checkout: PathBuf,
    base: String,
    executable: PathBuf,
    digest: String,
}

/// Keep the protected checkout, staged policy and record alive until publication ends. The build
/// lease ends once the policy is staged.
pub struct Preparation {
    record: PathBuf,
    _policy: tempfile::TempPath,
    ci_cli: Option<tempfile::TempPath>,
    _checkout: Disposable,
}

impl Preparation {
    /// Supply the private preparation record to the legacy hook's bounded child.
    pub fn record(&self) -> &Path {
        &self.record
    }

    /// The CI CLI built beside the policy, for the legacy hook's preflight to use as it is.
    pub fn ci_cli(&self) -> Option<&Path> {
        self.ci_cli.as_deref()
    }

    /// Locate the protected copy of the unchanged legacy hook beside its imports.
    pub fn legacy_hook(&self) -> PathBuf {
        self._checkout.path().join(LEGACY_HOOK)
    }
}

/// Build policy from one protected revision before entering the bounded push check.
pub fn prepare_publication(
    repository: &Path,
    base: &str,
    cargo: Command,
) -> Result<Preparation, String> {
    prepare_with(repository, base, cargo, policy_lease, true)
}

/// Prepare with the build lease of the caller's choice for the protected checkout.
fn prepare_with(
    repository: &Path,
    base: &str,
    mut cargo: Command,
    lease: impl FnOnce(&Path, &mut Command) -> Result<Lease, String>,
    with_ci_cli: bool,
) -> Result<Preparation, String> {
    let checkout = detached(repository, base)?;
    let root = checkout.path();
    for path in [MANIFEST, TRAILERS, EXEMPT, NEW_CODE, SCRUB, LEGACY_HOOK]
        .into_iter()
        .chain(SCRUB_RULES)
    {
        require_file(&root.join(path))
            .map_err(|_| format!("writer publication: missing protected {path}"))?;
    }
    // The legacy hook refreshes tracking refs from its own checkout. The private
    // clone's default origin is the source worktree, which might be detached.
    if let Ok(origin) = git_text(repository, &["remote", "get-url", "origin"]) {
        let url = protected_origin(repository, &origin)
            .map_err(|_| "writer publication: cannot resolve protected hook origin")?;
        run_git(
            publication_git(root)
                .args(["remote", "set-url", "origin"])
                .arg(url),
        )
        .map_err(|_| "writer publication: cannot configure protected hook origin")?;
    }
    run_git(publication_git(root).args(["update-ref", MAIN, base]))
        .map_err(|_| "writer publication: cannot set the protected hook checkout pin")?;
    // A program built from this very commit by this toolchain is reused after the checks of the
    // cache; only what is missing is built, under the lease.
    let cache = locate_cache(&cargo, root, base);
    let wants_ci = with_ci_cli && root.join(CI_MANIFEST).is_file();
    let kept_policy = cache
        .as_ref()
        .and_then(|c| c.take(POLICY, "head-gate-policy-"));
    let kept_ci = cache
        .as_ref()
        .filter(|_| wants_ci)
        .and_then(|c| c.take(CI_CLI, "ci-cli-"));
    let lease = if kept_policy.is_none() || (wants_ci && kept_ci.is_none()) {
        lease(root, &mut cargo).map_err(|error| {
            format!(
                "writer publication: policy lease: {}",
                crate::redact::redact(&error)
            )
        })?
    } else {
        None
    };
    cargo
        .env_remove("PG_POLICY_BIN")
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    // The legacy hook's preflight builds the CI CLI in its own temporary tree when
    // none is named; build it here, where the build lease is held and no clock runs.
    let mut ci_builder = (wants_ci && kept_ci.is_none()).then(|| duplicate(&cargo));
    let executable = match kept_policy {
        Some(program) => program,
        None => {
            let built = build_policy(&mut cargo, root).map_err(|error| {
                format!("writer publication: {}", crate::redact::redact(&error))
            })?;
            if let Some(cache) = &cache {
                cache.keep(POLICY, &built);
            }
            built
        }
    };
    let ci_cli = match ci_builder.as_mut() {
        Some(builder) => {
            let built =
                build_bin(builder, root, CI_MANIFEST, "plangraph", "ci-cli-").map_err(|error| {
                    format!("writer publication: {}", crate::redact::redact(&error))
                })?;
            if let Some(cache) = &cache {
                cache.keep(CI_CLI, &built);
            }
            Some(built)
        }
        None => kept_ci,
    };
    let digest = digest(&executable)?;
    // Both staged programs are private copies and nothing after them reads the target: the
    // legacy hook starts builds that need the exclusive lease of the same target.
    drop(lease);
    let record = Record {
        repository: git_identity(repository)?,
        checkout: root.to_owned(),
        base: base.to_owned(),
        executable: executable.to_path_buf(),
        digest,
    };
    let record_path = root.join(".git/writer-policy.json");
    record_io::atomic_write_private(
        &record_path,
        &serde_json::to_vec(&record).map_err(|_| "cannot encode protected policy record")?,
    )
    .map_err(|_| "cannot store protected policy record")?;
    Ok(Preparation {
        record: record_path,
        _policy: executable,
        ci_cli,
        _checkout: checkout,
    })
}

/// Check one native publication with fresh protected policy and exact committed content.
pub fn check(
    repository: &Path,
    head: &str,
    remote: &str,
    python: &Path,
    cargo: Command,
) -> Result<Checks, String> {
    check_with(repository, head, remote, python, cargo, policy_lease)
}

/// `check` for a caller that already holds its build lease and must not wait for another.
pub fn check_with(
    repository: &Path,
    head: &str,
    remote: &str,
    python: &Path,
    cargo: Command,
    lease: impl FnOnce(&Path, &mut Command) -> Result<Lease, String>,
) -> Result<Checks, String> {
    let base = resolve_protected_base(repository)?;
    let preparation = prepare_with(repository, &base, cargo, lease, false)?;
    check_prepared(
        repository,
        &base,
        head,
        remote,
        python,
        preparation.record(),
    )
}

/// Run protected commit, language and scrub checks without starting a build.
pub fn check_prepared(
    repository: &Path,
    base: &str,
    head: &str,
    remote: &str,
    python: &Path,
    preparation: &Path,
) -> Result<Checks, String> {
    let record = verify_preparation(repository, base, preparation)?;
    let candidate = detached(repository, head)?;
    let root = candidate.path();
    let policy = &record.checkout;
    let deadline = Instant::now() + BUDGET;
    let mut runner = CheckRunner::prepared(policy, &record.executable);
    let mut commit = protected_python(root, python);
    commit
        .arg(policy.join(TRAILERS))
        .args(["check", "--base", base, "--head", head, "--exempt", EXEMPT]);
    step(&mut runner, TRAILERS, &mut commit, Policy::None, deadline)?;

    // The wrapper derives its repository root from its location. Its private,
    // extensionless copy is outside the candidate's test source inventory.
    let staging = record_io::private_temp_dir(root, ".pg-publication-", "")
        .map_err(|_| "cannot stage protected new-code wrapper")?;
    let wrapper = staging.path().join("new-code");
    let script =
        fs::read(policy.join(NEW_CODE)).map_err(|_| "cannot read protected new-code wrapper")?;
    record_io::atomic_write_private(&wrapper, &script)
        .map_err(|_| "cannot stage protected new-code wrapper")?;
    let mut language = protected_python(root, python);
    language
        .arg(wrapper)
        .env("NEWCODE_BASE", base)
        .env("CLASS_SEARCH_BASE", base);
    step(
        &mut runner,
        NEW_CODE,
        &mut language,
        Policy::NewCode,
        deadline,
    )?;

    let private = private_remote(repository, remote)?;
    let (words, explicit) = scrub_words(repository, private)?;
    let mut scrub = protected_python(repository, python);
    scrub
        .arg(policy.join(SCRUB))
        .arg(repository)
        .args(["--base", base, "--head", head]);
    for path in SCRUB_RULES {
        scrub.arg("--rules").arg(policy.join(path));
    }
    if let Some(rules) = std::env::var_os("PLANGRAPH_SCRUB_RULES").filter(|path| !path.is_empty()) {
        let rules = repository.join(rules);
        if !rules.is_file() || fs::File::open(&rules).is_err() {
            return Err("public scrub: site rules are inaccessible".into());
        }
        scrub.arg("--rules").arg(rules);
    }
    if let Some(words) = words {
        if !private {
            scrub.arg("--words").arg(words);
        } else if explicit {
            // Use the protected parser to verify an explicit private list without
            // applying it to private-remote content.
            let empty = staging.path().join("empty");
            fs::create_dir(&empty)
                .map_err(|_| "public scrub: cannot prepare private word list validation")?;
            let mut verify = protected_python(repository, python);
            verify
                .arg(policy.join(SCRUB))
                .arg(empty)
                .arg("--words")
                .arg(words);
            let output = host_command::capture_with_environment_until(&mut verify, deadline)
                .map_err(|_| "public scrub: private word list validation did not finish")?;
            if !output.status.success() {
                return Err("public scrub: invalid private word list".into());
            }
        }
    }
    step(&mut runner, SCRUB, &mut scrub, Policy::None, deadline)?;
    if git_text(root, &["rev-parse", "HEAD"])? != head {
        return Err("writer publication: candidate changed during checks".into());
    }
    Ok(runner.finish())
}

/// Check the record against this repository, the pinned base and the staged executable.
fn verify_preparation(repository: &Path, base: &str, path: &Path) -> Result<Record, String> {
    verify_preparation_within(repository, base, path, STATUS_LIMIT)
}

/// `verify_preparation` with the time its one status scan may take.
fn verify_preparation_within(
    repository: &Path,
    base: &str,
    path: &Path,
    limit: Duration,
) -> Result<Record, String> {
    let refusal = "missing or stale protected policy; retry with the managed pre-push hook";
    let bytes = fs::read(path).map_err(|_| refusal)?;
    let record: Record = serde_json::from_slice(&bytes).map_err(|_| refusal)?;
    if record.repository != git_identity(repository)?
        || record.base != base
        || record.checkout.join(".git/writer-policy.json") != path
        || git_text(&record.checkout, &["rev-parse", "HEAD"])
            .ok()
            .as_deref()
            != Some(base)
    {
        return Err(refusal.into());
    }
    if !checkout_unchanged(&record.checkout, limit)?
        || digest(&record.executable).ok().as_ref() != Some(&record.digest)
    {
        return Err(refusal.into());
    }
    Ok(record)
}

/// Report whether tracked files match the pinned commit; a scan that ran out of time is not an answer.
fn checkout_unchanged(checkout: &Path, limit: Duration) -> Result<bool, String> {
    let mut status = publication_git(checkout);
    status.args(["status", "--porcelain", "--untracked-files=no"]);
    match host_command::capture_with_environment(&mut status, limit) {
        Ok(output) => Ok(output.status.success() && output.stdout.is_empty()),
        Err(error) if error.kind() == io::ErrorKind::TimedOut => Err(UNCHECKED.into()),
        Err(_) => Ok(false),
    }
}

/// Copy a command's program, environment and directory before arguments are added to it.
fn duplicate(command: &Command) -> Command {
    let mut copy = Command::new(command.get_program());
    copy.args(command.get_args());
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => copy.env(key, value),
            None => copy.env_remove(key),
        };
    }
    if let Some(directory) = command.get_current_dir() {
        copy.current_dir(directory);
    }
    copy
}

/// Use shared object storage without registering another linked worktree or running checkout hooks.
fn detached(repository: &Path, revision: &str) -> Result<Disposable, String> {
    if !matches!(revision.len(), 40 | 64)
        || !revision
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("writer publication requires a full commit ID".into());
    }
    let source = repository
        .canonicalize()
        .map_err(|_| "cannot resolve publication repository")?;
    Disposable::temporary("pg-writer-publication-", |target| {
        let mut git = publication_git(&source);
        run_git(
            git.args(["clone", "--quiet", "--shared", "--no-checkout", "--"])
                .arg(&source)
                .arg(target),
        )?;
        for args in [
            vec!["update-ref", "--no-deref", "HEAD", revision],
            vec!["read-tree", revision],
            vec!["checkout-index", "-u", "--all"],
        ] {
            run_git(publication_git(target).args(args))?;
        }
        Ok(())
    })
    .map_err(|_| "writer publication: cannot create committed checkout".into())
}

/// The cache of programs for this protected commit and toolchain, beside the writer build target
/// on the host's work drive. Without a resolved target or a toolchain that names itself there is
/// none, and everything is built as before.
fn locate_cache(cargo: &Command, root: &Path, base: &str) -> Option<cache::Cache> {
    #[cfg(target_os = "linux")]
    {
        let parent = crate::cargo_build_target::resolve_writer().ok()?.primary;
        let mut version = Command::new(cargo.get_program());
        version.arg("-vV").current_dir(root);
        for (key, value) in cargo.get_envs() {
            match value {
                Some(value) => version.env(key, value),
                None => version.env_remove(key),
            };
        }
        let output =
            host_command::capture_with_environment(&mut version, Duration::from_secs(20)).ok()?;
        let mut identity = output.stdout;
        identity.extend_from_slice(&output.stderr);
        (!identity.is_empty()).then(|| cache::Cache::new(&parent, base, &identity))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (cargo, root, base);
        None
    }
}

/// Get the common Git directory so sibling worktrees share one repository identity.
fn git_identity(repository: &Path) -> Result<PathBuf, String> {
    let directory = git_text(
        repository,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    Path::new(&directory)
        .canonicalize()
        .map_err(|_| "cannot resolve publication Git directory".into())
}

/// Read bounded Git output without printing remote names or repository paths.
fn run_git(command: &mut Command) -> io::Result<Output> {
    let output = host_command::capture_with_environment(command, Duration::from_secs(20))?;
    if !output.status.success() {
        return Err(io::Error::other("publication Git command failed"));
    }
    Ok(output)
}

/// Read a Git object name or path.
fn git_text(repository: &Path, args: &[&str]) -> Result<String, String> {
    let output =
        run_git(publication_git(repository).args(args)).map_err(|error| error.to_string())?;
    Ok(String::from_utf8(output.stdout)
        .map_err(|_| "invalid publication Git response")?
        .trim_end()
        .to_owned())
}

/// Preserve gate labels while redacting private diagnostics.
fn step(
    runner: &mut CheckRunner<'_>,
    script: &str,
    command: &mut Command,
    policy: Policy,
    deadline: Instant,
) -> Result<(), String> {
    let name = script.rsplit('/').next().unwrap_or(script);
    runner
        .run_step(
            name,
            command,
            policy,
            || Command::new("cargo"),
            |_| Ok(None),
            Some(deadline),
        )
        .map_err(|error| crate::redact::redact(&error))
}

/// Hash a staged policy without reading the executable into memory.
fn digest(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|_| "staged policy is unreadable")?;
    let mut digest = Sha256::new();
    let mut bytes = [0; 32 * 1024];
    loop {
        let count = file
            .read(&mut bytes)
            .map_err(|_| "staged policy is unreadable")?;
        if count == 0 {
            return Ok(format!("{:x}", digest.finalize()));
        }
        digest.update(&bytes[..count]);
    }
}
