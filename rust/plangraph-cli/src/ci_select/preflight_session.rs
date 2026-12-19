//! The native side of preflight's per-run environment and staging directory.
use std::{collections::BTreeMap, env, fs, io, path::PathBuf};

use serde_json::Value;

use super::preflight_cargo::{BindRequest, Binding, BINDING};

pub(super) type Environment = BTreeMap<String, String>;

/// Resolve the checked revision once and create private storage for staged executables.
pub(super) fn begin(input: Value) -> Result<Value, String> {
    let (root, base, head, owner, token, mut environment): (
        PathBuf,
        String,
        String,
        u32,
        u64,
        Environment,
    ) = serde_json::from_value(input).map_err(|error| error.to_string())?;
    let stage = directory(owner, token);
    let mut options = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        options.mode(0o700);
    }
    let binding = Binding::resolve(BindRequest { root, base, head }, stage.clone());
    let encoded = serde_json::to_string(&binding).map_err(|error| error.to_string())?;
    options
        .create(&stage)
        .map_err(|error| format!("preflight staging: {error}"))?;
    environment.insert(BINDING.into(), encoded);
    serde_json::to_value(environment).map_err(|error| error.to_string())
}

/// Remove the staging directory owned by this Python preflight invocation.
pub(super) fn end(input: Value) -> Result<Value, String> {
    let (owner, token): (u32, u64) =
        serde_json::from_value(input).map_err(|error| error.to_string())?;
    let stage = directory(owner, token);
    match fs::symlink_metadata(&stage) {
        Ok(metadata) if private_directory(&metadata) => {
            fs::remove_dir_all(stage)
                .map_err(|error| format!("preflight staging cleanup: {error}"))?;
        }
        Ok(_) => return Err("preflight staging is no longer a private directory".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(format!("preflight staging cleanup: {error}")),
    }
    Ok(Value::Null)
}

/// Keep independent controller processes and nested runs in distinct directories.
fn directory(owner: u32, token: u64) -> PathBuf {
    env::temp_dir().join(format!("preflight-build-{owner}-{token:x}"))
}

/// Refuse redirected or foreign staging roots.
fn private_directory(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid reads the current process identity.
        let uid = unsafe { libc::geteuid() };
        metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_dir() && !metadata.file_type().is_symlink()
    }
}
