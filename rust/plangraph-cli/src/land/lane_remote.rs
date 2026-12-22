//! The delete remote of one run: the land App that authenticates to it, and the fresh `main` and
//! branch heads read from it.
use super::app_token::{AppAuth, AppKey};
use super::lane_proof::out;
use crate::site::config::LandApp;
use pg_worker_core::{
    lane_delete::{self, run_git_as},
    lane_repo,
    remote_auth::RemoteAuth,
};
use std::path::Path;

/// The App of a real run against a hosted remote, proven by a first token.
pub(super) fn land_app(
    repo: &Path,
    remote: &str,
    home: &Path,
    config: &LandApp,
) -> Result<AppAuth, String> {
    let key = AppKey::load(home, config)?;
    let address = lane_repo::token_address(repo, remote)?;
    let mut app = AppAuth::bind(key, address, config)?;
    app.token()?;
    Ok(app)
}

pub(super) fn token(app: &mut Option<AppAuth>) -> Result<Option<RemoteAuth>, String> {
    app.as_mut().map(AppAuth::token).transpose()
}

/// Object names are read as 40 hex digits: another format would list no branch at all.
pub(super) fn require_sha1(repo: &Path) -> Result<(), String> {
    match out(repo, &["rev-parse", "--show-object-format"])?.trim() {
        "sha1" => Ok(()),
        other => Err(format!(
            "the repository uses the {other} object format and lane-cleanup supports only sha1"
        )),
    }
}

/// Fetch every branch, so that each head of this run is judged against objects held here.
pub(super) fn refresh(repo: &Path, auth: Option<&RemoteAuth>, remote: &str) -> Result<(), String> {
    let heads = format!("+refs/heads/*:refs/remotes/{remote}/*");
    let args = [
        "fetch",
        "--no-recurse-submodules",
        "--prune",
        "--no-tags",
        "--quiet",
        remote,
        &heads,
    ];
    let o = run_git_as(repo, auth, &args, 900).map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err("fetch of fresh main and branch heads failed".into());
    }
    Ok(())
}

/// `(ref, sha)` of every branch; a line that does not name both is no branch to delete.
pub(super) fn remote_heads(
    repo: &Path,
    auth: Option<&RemoteAuth>,
    remote: &str,
) -> Result<Vec<(String, String)>, String> {
    let o = run_git_as(repo, auth, &["ls-remote", remote, "refs/heads/*"], 300)
        .map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err("reading the remote branches failed".into());
    }
    Ok(String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(sha, name)| {
            lane_delete::valid_sha(sha) && name.starts_with(lane_delete::BRANCH_PREFIX)
        })
        .map(|(sha, name)| (name.to_string(), sha.to_string()))
        .collect())
}
