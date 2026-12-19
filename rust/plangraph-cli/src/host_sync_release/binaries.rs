//! Select the binaries deployed to the receiving host's roles.
use super::{executable, plan, ReleaseReceipt, ReleaseStamp};
use crate::deploy_manifest;
use std::{io, path::Path};

pub(super) type Planner = fn(&serde_json::Value, bool) -> Result<Vec<plan::Binary>, String>;

/// Read the deployment manifest and the receiving host's configured roles.
pub(super) fn deployed(
    repo: &Path,
    release: &ReleaseStamp,
    home: &Path,
    keeper: bool,
) -> io::Result<Vec<plan::Binary>> {
    let manifest = release.manifest(repo)?;
    let config = pg_worker_core::host_profile::HostProfile::config_directory(home);
    let mut roles = deploy_manifest::this_host_roles(&config).map_err(io::Error::other)?;
    if keeper {
        roles.insert("keeper".into());
    }
    Ok(manifest
        .binaries_for(&roles)
        .into_iter()
        .map(|(package, bin)| (package.into(), bin.into()))
        .collect())
}

/// Include every binary deployed to the host in the checked Cargo invocation.
pub(super) fn prepare(
    metadata: &serde_json::Value,
    keeper: bool,
    planner: Planner,
    deployed: &[plan::Binary],
) -> Result<(Vec<plan::Binary>, Vec<String>), String> {
    let mut binaries = planner(metadata, keeper)?;
    for (package, bin) in deployed {
        if !plan::builds(metadata, package, bin) {
            return Err(format!(
                "deploy manifest names {package}/{bin}, which Cargo does not build"
            ));
        }
    }
    binaries.extend_from_slice(deployed);
    binaries.sort();
    binaries.dedup();
    let args = plan::build_args(&binaries);
    plan::check_build(metadata, &args, keeper)?;
    Ok((binaries, args))
}

/// Validate that an installed receipt covers the receiver's current deployment inventory.
pub(super) fn check_receipt(receipt: &ReleaseReceipt, wanted: &[plan::Binary]) -> io::Result<()> {
    for (package, bin) in wanted {
        if !receipt.binaries.contains_key(&executable(bin)) {
            return Err(io::Error::other(format!(
                "release receipt lacks deployed binary {package}/{bin}"
            )));
        }
    }
    Ok(())
}
