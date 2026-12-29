//! Sandbox and environment of the native Codex writer child (AGENT-JAIL step 1).
//!
//! The writer profile grants network access and names extra writable roots.
//! The allowlist below controls the environment passed to Codex.
pub(crate) use pg_worker_core::host_readiness::{
    writer_git_dirs as git_dirs, writer_sandbox_args as sandbox_args,
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};

/// Exact variable names the writer child receives (no prefix match). `PATH` is set separately from the admitted tool path.
/// Harness auth stays (`CODEX_HOME`, `OPENAI_*`). Git, proxy and TLS settings support
/// commits and builds.
pub(crate) const ENV_ALLOW: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_COLLATE",
    "LC_CTYPE",
    "LC_MESSAGES",
    "LC_MONETARY",
    "LC_NUMERIC",
    "LC_TIME",
    "LC_ADDRESS",
    "LC_IDENTIFICATION",
    "LC_MEASUREMENT",
    "LC_NAME",
    "LC_PAPER",
    "LC_TELEPHONE",
    "TZ",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "CODEX_HOME",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "PLANGRAPH_CARGO_TARGET_DIR",
];

fn allowed(name: &OsStr) -> bool {
    name.to_str().is_some_and(|n| ENV_ALLOW.contains(&n))
}

/// The inherited variables the writer child may keep.
pub(crate) fn allowed_env(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    inherited
        .into_iter()
        .filter(|(name, _)| allowed(name))
        .collect()
}

/// Replace the command's environment with the allowlisted `inherited` variables and `path`.
pub(crate) fn apply_env(
    command: &mut Command,
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
    path: &str,
) {
    command
        .env_clear()
        .envs(allowed_env(inherited))
        .env("PATH", path);
}

/// Copy only account public host-key records to the supervisor's per-turn file.
pub(crate) fn account_host_keys(
    home: &Path,
    state: &Path,
) -> io::Result<Option<tempfile::NamedTempFile>> {
    use pg_worker_core::run::record_file::{read_bytes, ReadError};
    let ssh = home.join(".ssh");
    let invalid = || io::Error::other("invalid account OpenSSH public host-key source");
    match ssh.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        _ => return Err(invalid()),
    }
    let mut public = tempfile::NamedTempFile::new_in(state)?;
    for name in ["known_hosts", "known_hosts2"] {
        let path = ssh.join(name);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if path.symlink_metadata().is_ok_and(|meta| meta.nlink() != 1) {
                return Err(invalid());
            }
        }
        let bytes = match read_bytes(&path) {
            Ok(bytes) => bytes,
            Err(ReadError::Missing) => continue,
            Err(ReadError::Invalid) => return Err(invalid()),
        };
        let lines = std::str::from_utf8(&bytes).map_err(|_| invalid())?.lines();
        for line in lines.map(|line| line.trim_start_matches([' ', '\t'])) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let record = public_host_record(line).ok_or_else(invalid)?;
            writeln!(public, "{record}")?;
        }
    }
    Ok((public.as_file().metadata()?.len() > 0).then_some(public))
}

/// Keep OpenSSH host patterns and trust markers, with the public key and no comment.
fn public_host_record(line: &str) -> Option<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let count = if line.starts_with('@') { 4 } else { 3 };
    let fields: Vec<_> = line
        .split([' ', '\t'])
        .filter(|field| !field.is_empty())
        .take(count)
        .collect();
    let (kind, key) = match fields.as_slice() {
        ["@revoked" | "@cert-authority", _, kind, key] => (kind, key),
        [host, kind, key] if !host.starts_with('@') => (kind, key),
        _ => return None,
    };
    let bytes = STANDARD.decode(key).ok()?;
    let size = (kind.len() as u32).to_be_bytes();
    let kind_matches = bytes.strip_prefix(&size)?.starts_with(kind.as_bytes());
    (kind_matches && matches!(kind.split_once('-')?.0, "ssh" | "ecdsa" | "sk"))
        .then(|| fields.join(" "))
}

/// Set strict Git SSH verification with an optional supervisor-owned public host-key file.
pub(crate) fn ssh_transport<'a>(
    source: Option<&Path>,
    writable: impl IntoIterator<Item = &'a Path>,
) -> Result<(String, Option<PathBuf>), String> {
    const SSH: &str = "ssh -F none -o StrictHostKeyChecking=yes -o UpdateHostKeys=no -o VerifyHostKeyDNS=no -o IdentityAgent=none -o IdentityFile=none -o BatchMode=yes";
    let Some(source) = source else {
        return Ok((format!("{SSH} -o UserKnownHostsFile=none"), None));
    };
    let invalid =
        "writer SSH known-hosts source must be an absolute public file outside writable roots";
    if !source.is_absolute() {
        return Err(invalid.into());
    }
    let public = source.canonicalize().map_err(|_| invalid)?;
    let tmp = std::env::temp_dir();
    let slash_tmp = if cfg!(unix) { Path::new("/tmp") } else { &tmp };
    let in_root = |root: &Path| {
        public.starts_with(root) || root.canonicalize().is_ok_and(|p| public.starts_with(p))
    };
    let writable =
        writable.into_iter().any(in_root) || [tmp.as_path(), slash_tmp].into_iter().any(in_root);
    if !public.is_file() || writable {
        return Err(invalid.into());
    }
    let path = public.to_str().ok_or(invalid)?;
    let path = if cfg!(windows) {
        let native = path.replace('\\', "/");
        native.replacen("//?/UNC/", "//", 1).replacen("//?/", "", 1)
    } else {
        path.into()
    };
    if path.contains(['%', '$', '~', '"', '\\', '\r', '\n']) {
        return Err(invalid.into());
    }
    let option = format!("UserKnownHostsFile=\"{path}\"");
    let option = shlex::try_quote(&option).map_err(|_| invalid)?;
    Ok((format!("{SSH} -o {option}"), Some(public)))
}

/// Extra writable roots: the shared cargo target, the review directory, the run directory and the
/// git directories (the worktree's commits land there). The worktree itself is the workspace root
/// and is writable by the mode.
pub(crate) fn writable_roots(
    cargo_target: &Path,
    reviews: &Path,
    run_dir: &Path,
    git_dirs: &[PathBuf],
) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for root in [cargo_target, reviews, run_dir]
        .into_iter()
        .chain(git_dirs.iter().map(PathBuf::as_path))
    {
        if !roots.iter().any(|known| known == root) {
            roots.push(root.to_path_buf());
        }
    }
    roots
}

#[cfg(test)]
#[path = "native_writer_sandbox_tests.rs"]
mod tests;
