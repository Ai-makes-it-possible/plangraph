//! Bind publication policy to a private protected-base checkout and the outgoing commit.
use super::{build_bin, build_policy, policy_lease, CheckRunner, Checks, Lease, Policy, MANIFEST};
use crate::{host_command, run::record_io};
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

#[cfg(target_os = "linux")]
pub(crate) use native::home as native_preparation_home;
#[cfg(target_os = "linux")]
pub use native::{export_native_preparation, NativePreparation};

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
/// Signals that the hook needs fresh protected policy because its base moved.
pub const PROTECTED_BASE_CHANGED: &str =
    "writer publication: protected origin/main changed during push";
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
    /// The CI CLI staged beside the policy, if one was built.
    #[serde(default)]
    ci_cli: Option<PathBuf>,
}

/// Keep the protected checkout, staged policy and record alive until publication ends. The build
/// lease ends once the policy is staged.
pub struct Preparation {
    record: PathBuf,
    ci_cli: Option<PathBuf>,
    _owned: Option<(
        tempfile::TempPath,
        Option<tempfile::TempPath>,
        tempfile::TempDir,
    )>,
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
        self.record.ancestors().nth(2).unwrap().join(LEGACY_HOOK)
    }
}

#[cfg(target_os = "linux")]
mod native {
    use super::*;
    use crate::run::group_unix::{parse_process_stat, proc_start_time};
    use std::{cell::RefCell, ffi::OsStr, os::unix::fs::MetadataExt};

    pub(super) const HANDOFF: &str = "PLANGRAPH_NATIVE_POLICY_HANDOFF";
    const PREFIX: &str = "pg-writer-publication-";
    const OWNER: &str = ".git/writer-policy-owner.json";
    const REFUSAL: &str = "writer publication: invalid native protected policy handoff";

    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Owner {
        worktree: PathBuf,
        head: String,
        pid: u32,
        start: u64,
    }

    struct Pending {
        worktree: PathBuf,
        preparation: Option<Preparation>,
    }

    thread_local! {
        static NATIVE: RefCell<Option<Pending>> = const { RefCell::new(None) };
    }

    /// Own the private native preparation on this thread for the control guard's lifetime.
    pub struct NativePreparation(Option<Pending>);

    impl NativePreparation {
        /// Bind protected staging to this exact worktree during native publication.
        pub fn enter(worktree: &Path) -> Result<Self, String> {
            let worktree = worktree.canonicalize().map_err(|_| REFUSAL)?;
            Ok(Self(NATIVE.replace(Some(Pending {
                worktree,
                preparation: None,
            }))))
        }
    }

    impl Drop for NativePreparation {
        /// Delete this publication's inputs before releasing writer control.
        fn drop(&mut self) {
            drop(NATIVE.replace(self.0.take()));
        }
    }

    /// Resolve the account's host-only home without using caller-supplied environment paths.
    pub(crate) fn home() -> Result<PathBuf, String> {
        #[cfg(all(debug_assertions, feature = "test-support"))]
        if std::env::var_os("PG_PUBLICATION_FIXTURE_CHILD").is_some() {
            return std::env::home_dir().ok_or_else(|| REFUSAL.into());
        }
        crate::user_database::account_home()
            .and_then(fs::canonicalize)
            .map_err(|_| REFUSAL.into())
    }

    /// Select host-owned storage only for the worktree bound to the current native scope.
    pub(super) fn publication_home(worktree: &Path) -> Result<Option<PathBuf>, String> {
        NATIVE.with_borrow(|state| {
            let Some(state) = state else { return Ok(None) };
            let home = home()?;
            if state.worktree != worktree.canonicalize().map_err(|_| REFUSAL)?
                || home.starts_with(&state.worktree)
            {
                return Err(REFUSAL.into());
            }
            Ok(Some(home))
        })
    }

    /// Keep only a preparation that has completed the native checks, with its producer identity.
    pub(super) fn retain(
        worktree: &Path,
        head: &str,
        preparation: Preparation,
    ) -> Result<(), String> {
        NATIVE.with_borrow_mut(|state| {
            let state = state.as_mut().ok_or(REFUSAL)?;
            if state.worktree != worktree.canonicalize().map_err(|_| REFUSAL)? {
                return Err(REFUSAL.into());
            }
            let pid = std::process::id();
            let owner = Owner {
                worktree: state.worktree.clone(),
                head: head.to_owned(),
                pid,
                start: proc_start_time(Path::new("/proc"), pid).ok_or(REFUSAL)?,
            };
            let checkout = preparation.record().ancestors().nth(2).ok_or(REFUSAL)?;
            let bytes = serde_json::to_vec(&owner).map_err(|_| REFUSAL)?;
            record_io::atomic_write_private(&checkout.join(OWNER), &bytes).map_err(|_| REFUSAL)?;
            state.preparation = Some(preparation);
            Ok(())
        })
    }

    /// Pass a lookup token only to this Git command, with the private inputs still owned by the guard.
    pub fn export_native_preparation(worktree: &Path, git: &mut Command) -> Result<(), String> {
        git.env_remove(HANDOFF);
        NATIVE.with_borrow(|state| {
            if let Some(state) = state {
                if state.worktree != worktree.canonicalize().map_err(|_| REFUSAL)? {
                    return Err(REFUSAL.into());
                }
                let preparation = state.preparation.as_ref().ok_or(REFUSAL)?;
                let token = preparation
                    .record()
                    .ancestors()
                    .nth(2)
                    .and_then(Path::file_name)
                    .ok_or(REFUSAL)?;
                git.env(HANDOFF, token);
            }
            Ok(())
        })
    }

    /// Admit only host-owned storage from a live native ancestor with this exact worktree and head.
    pub(super) fn receive(
        worktree: &Path,
        base: &str,
        token: &OsStr,
    ) -> Result<Preparation, String> {
        let token = token.to_str().ok_or(REFUSAL)?;
        let suffix = token.strip_prefix(PREFIX).ok_or(REFUSAL)?;
        if suffix.len() != 6 || !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(REFUSAL.into());
        }
        let checkout = home()?.join(token);
        let directory = fs::symlink_metadata(&checkout).map_err(|_| REFUSAL)?;
        // SAFETY: geteuid has no arguments and cannot fail.
        if !directory.is_dir()
            || directory.mode() & 0o077 != 0
            || directory.uid() != unsafe { libc::geteuid() }
            || !fs::symlink_metadata(checkout.join(".git")).is_ok_and(|git| git.is_dir())
        {
            return Err(REFUSAL.into());
        }
        let owner_file = checkout.join(OWNER);
        require_file(&owner_file).map_err(|_| REFUSAL)?;
        let owner: Owner = serde_json::from_slice(&fs::read(owner_file).map_err(|_| REFUSAL)?)
            .map_err(|_| REFUSAL)?;
        if !publisher_is_ancestor(&owner)
            || owner.worktree != worktree.canonicalize().map_err(|_| REFUSAL)?
            || git_text(worktree, &["rev-parse", "HEAD"])? != owner.head
        {
            return Err(REFUSAL.into());
        }
        let record = checkout.join(".git/writer-policy.json");
        let verified = verify_preparation(worktree, base, &record)?;
        if verified.executable.parent() != Some(checkout.join(".git").as_path())
            || !crate::env_check::can_execute(&verified.executable)
            || !git_text(
                &checkout,
                &["status", "--porcelain", "--untracked-files=all"],
            )?
            .is_empty()
        {
            return Err(REFUSAL.into());
        }
        let ci_cli = verified.ci_cli.filter(|cli| {
            cli.parent() == Some(checkout.join(".git").as_path())
                && crate::env_check::can_execute(cli)
        });
        Ok(Preparation {
            record,
            ci_cli,
            _owned: None,
        })
    }

    /// Reject copied or orphaned tokens and PID reuse without relying on the process environment.
    fn publisher_is_ancestor(owner: &Owner) -> bool {
        let mut pid = std::process::id();
        for _ in 0..32 {
            let Some(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|text| parse_process_stat(&text))
            else {
                return false;
            };
            if stat.pid == owner.pid {
                return pid != std::process::id() && stat.start == owner.start && !stat.exited();
            }
            if stat.parent == 0 || stat.parent == pid {
                return false;
            }
            pid = stat.parent;
        }
        false
    }

    /// A path from the environment cannot select a caller-created preparation directory.
    #[cfg(test)]
    #[test]
    fn native_handoff_rejects_ambient_record_paths() {
        let path = tempfile::tempdir().unwrap();
        let attempted = path.path().join("pg-writer-publication-sample");
        fs::create_dir(&attempted).unwrap();
        let error = receive(path.path(), "base", attempted.as_os_str()).err();
        assert_eq!(error.as_deref(), Some(REFUSAL));
    }

    /// An ancestor PID alone cannot revive a preparation after the original publisher exited.
    #[cfg(test)]
    #[test]
    fn native_handoff_checks_ancestor_start_time() {
        // SAFETY: getppid has no arguments and returns this process's real parent.
        let pid = unsafe { libc::getppid() } as u32;
        let start = proc_start_time(Path::new("/proc"), pid).unwrap();
        let mut owner = Owner {
            worktree: PathBuf::new(),
            head: String::new(),
            pid,
            start,
        };
        assert!(publisher_is_ancestor(&owner));
        owner.start += 1;
        assert!(!publisher_is_ancestor(&owner));
    }
}

/// Build policy from one protected revision before entering the bounded push check.
pub fn prepare_publication(
    repository: &Path,
    base: &str,
    cargo: Command,
) -> Result<Preparation, String> {
    #[cfg(target_os = "linux")]
    if let Some(token) = std::env::var_os(native::HANDOFF) {
        return native::receive(repository, base, &token);
    }
    prepare_with(repository, base, cargo, policy_lease, true)
}

/// Prepare with the build lease of the caller's choice for the protected checkout.
fn prepare_with(
    repository: &Path,
    base: &str,
    cargo: Command,
    lease: impl FnOnce(&Path, &mut Command) -> Result<Lease, String>,
    with_ci_cli: bool,
) -> Result<Preparation, String> {
    prepare_in(repository, base, cargo, lease, None, with_ci_cli)
}

/// Keep a native preparation in the host's private home until the scoped push finishes.
fn prepare_in(
    repository: &Path,
    base: &str,
    mut cargo: Command,
    lease: impl FnOnce(&Path, &mut Command) -> Result<Lease, String>,
    home: Option<&Path>,
    with_ci_cli: bool,
) -> Result<Preparation, String> {
    let checkout = detached_in(repository, base, home)?;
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
    let stage = home.map(|_| root.join(".git"));
    // The caller's lease comes first, on a reuse as on a build: a lease it already holds is
    // handed over here and ended before the push, and the leased target names the cache.
    let lease = lease(root, &mut cargo).map_err(|error| {
        format!(
            "writer publication: policy lease: {}",
            crate::redact::redact(&error)
        )
    })?;
    let cache = locate_cache(&cargo, root, base);
    let wants_ci = with_ci_cli && root.join(CI_MANIFEST).is_file();
    let kept_policy = cache
        .as_ref()
        .and_then(|c| c.take(POLICY, stage.as_deref()));
    let kept_ci = cache
        .as_ref()
        .filter(|_| wants_ci)
        .and_then(|c| c.take(CI_CLI, stage.as_deref()));
    cargo
        .env_remove("PG_POLICY_BIN")
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    // The legacy hook's preflight builds the CI CLI in its own temporary tree when
    // none is named; build it here, where the build lease is held and no clock runs.
    let mut ci_builder = (wants_ci && kept_ci.is_none()).then(|| duplicate(&cargo));
    let executable = match kept_policy {
        Some(program) => program,
        None => {
            let built = build_policy(&mut cargo, root, stage.as_deref()).map_err(|error| {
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
            let built = build_bin(builder, root, CI_MANIFEST, "plangraph", stage.as_deref())
                .map_err(|error| {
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
    let ci_cli_path = ci_cli.as_ref().map(|path| path.to_path_buf());
    // Both staged programs are private copies and nothing after them reads the target: the
    // legacy hook starts builds that need the exclusive lease of the same target.
    drop(lease);
    let record = Record {
        repository: git_identity(repository)?,
        checkout: root.to_owned(),
        base: base.to_owned(),
        executable: executable.to_path_buf(),
        digest,
        ci_cli: ci_cli_path.clone(),
    };
    let record_path = root.join(".git/writer-policy.json");
    record_io::atomic_write_private(
        &record_path,
        &serde_json::to_vec(&record).map_err(|_| "cannot encode protected policy record")?,
    )
    .map_err(|_| "cannot store protected policy record")?;
    Ok(Preparation {
        record: record_path,
        ci_cli: ci_cli_path,
        _owned: Some((executable, ci_cli, checkout)),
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
    #[cfg(target_os = "linux")]
    let home = native::publication_home(repository)?;
    #[cfg(not(target_os = "linux"))]
    let home: Option<PathBuf> = None;
    // A native publication hands this preparation to the hook child, which needs the CI CLI.
    let preparation = prepare_in(
        repository,
        &base,
        cargo,
        lease,
        home.as_deref(),
        home.is_some(),
    )?;
    let checks = check_prepared(
        repository,
        &base,
        head,
        remote,
        python,
        preparation.record(),
    )?;
    #[cfg(target_os = "linux")]
    if home.is_some() {
        native::retain(repository, head, preparation)?;
    }
    Ok(checks)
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

/// The staged policy program of a preparation, after the checks of `check_prepared` on its record
/// (digest, base, repository). A caller's own program is never named here.
pub fn prepared_policy(
    repository: &Path,
    base: &str,
    preparation: &Path,
) -> Result<PathBuf, String> {
    verify_preparation(repository, base, preparation).map(|record| record.executable)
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
    require_file(path).map_err(|_| refusal)?;
    let bytes = fs::read(path).map_err(|_| refusal)?;
    let record: Record = serde_json::from_slice(&bytes).map_err(|_| refusal)?;
    if record.repository != git_identity(repository)?
        || record.checkout.join(".git/writer-policy.json") != path
        || git_text(&record.checkout, &["rev-parse", "HEAD"])
            .ok()
            .as_deref()
            != Some(record.base.as_str())
    {
        return Err(refusal.into());
    }
    if !checkout_unchanged(&record.checkout, limit)?
        || require_file(&record.executable).is_err()
        || digest(&record.executable).ok().as_ref() != Some(&record.digest)
    {
        return Err(refusal.into());
    }
    if record.base != base {
        return Err(PROTECTED_BASE_CHANGED.into());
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
fn detached(repository: &Path, revision: &str) -> Result<tempfile::TempDir, String> {
    detached_in(repository, revision, None)
}

/// Materialize exact committed objects in a private directory without checkout hooks.
fn detached_in(
    repository: &Path,
    revision: &str,
    home: Option<&Path>,
) -> Result<tempfile::TempDir, String> {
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
    let parent = home.map(Path::to_owned).unwrap_or_else(std::env::temp_dir);
    let directory = record_io::private_temp_dir(&parent, "pg-writer-publication-", "")
        .map_err(|_| "writer publication: cannot allocate private checkout")?;
    let target = directory.path();
    let populate = || -> io::Result<()> {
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
    };
    populate().map_err(|_| "writer publication: cannot create committed checkout")?;
    Ok(directory)
}

/// The cache of programs for this protected commit and toolchain, beside the build target the
/// caller leased (the one its command names). Without that target or a toolchain that names
/// itself there is none, and everything is built as before. The toolchain is named by its
/// `cargo -vV` and by the settings that change what the compiler produces.
fn locate_cache(cargo: &Command, root: &Path, base: &str) -> Option<cache::Cache> {
    #[cfg(target_os = "linux")]
    {
        let target = PathBuf::from(setting(cargo, "CARGO_TARGET_DIR")?);
        let parent = target.parent()?.to_owned();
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
        if !output.status.success() {
            return None;
        }
        let mut identity = output.stdout;
        identity.extend_from_slice(&output.stderr);
        for name in [
            "CARGO_BUILD_TARGET",
            "RUSTC",
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
            "RUSTFLAGS",
            "CARGO_BUILD_RUSTFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
        ] {
            identity.extend_from_slice(format!("\n{name}=").as_bytes());
            if let Some(value) = setting(cargo, name) {
                identity.extend_from_slice(value.as_encoded_bytes());
            }
        }
        (!identity.is_empty()).then(|| cache::Cache::new(&parent, base, &identity))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (cargo, root, base);
        None
    }
}

/// A setting of the build: the command's own, else this process's.
#[cfg(target_os = "linux")]
fn setting(cargo: &Command, name: &str) -> Option<std::ffi::OsString> {
    match cargo.get_envs().find(|(key, _)| *key == name) {
        Some((_, value)) => value.map(ToOwned::to_owned),
        None => std::env::var_os(name),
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
