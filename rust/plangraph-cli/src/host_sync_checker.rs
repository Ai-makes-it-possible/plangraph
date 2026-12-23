//! `handoff-check` is a binary of the release, no longer a tool of the router data checkout.
//! A host that linked the old script has that link where the release publishes, and maybe
//! earlier on PATH: only such a link is replaced, any other executable is reported.

use super::{atomic_symlink, resolve_bin_dir, resolve_on_path, Env, Options};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The checker's name among the fleet tools and the release binaries.
pub(crate) const CHECKER: &str = "handoff-check";

/// The target of `path` when it is a link to the router checkout's checker.
pub(crate) fn router_link(path: &Path) -> Option<PathBuf> {
    let target = fs::read_link(path).ok()?;
    target
        .ends_with(Path::new("router/bin").join(CHECKER))
        .then_some(target)
}

/// The host-sync row of the checker once the release installed it in the bin directory;
/// None before that, when the tool is looked up like the other fleet tools.
pub(super) fn native(options: &Options, env: &Env) -> Option<Result<String, String>> {
    let installed = resolve_bin_dir(options, env)
        .ok()?
        .join(format!("{CHECKER}{}", std::env::consts::EXE_SUFFIX));
    if !fs::symlink_metadata(&installed).is_ok_and(|meta| meta.is_file())
        || !super::is_executable(&installed)
    {
        return None;
    }
    let shown = installed.display();
    let Some(found) = resolve_on_path(CHECKER, env.path.as_deref()) else {
        return Some(Err(format!(
            "installed at {shown} but its directory is not on PATH"
        )));
    };
    let same = fs::canonicalize(&found)
        .ok()
        .zip(fs::canonicalize(&installed).ok())
        .is_some_and(|(a, b)| a == b);
    Some(if same {
        Ok(format!("OK {CHECKER}: {}", found.display()))
    } else if router_link(&found).is_some() {
        atomic_symlink(&installed, &found, CHECKER)
            .map(|()| format!("LINKED {CHECKER}: {} -> {shown}", found.display()))
    } else {
        Err(format!(
            "{} comes on PATH before the installed checker {shown}; remove it",
            found.display()
        ))
    })
}
