//! Environment projection for a review launch without managed Cargo placement.
use crate::cargo_build_target;
use serde::Deserialize;
use std::{collections::BTreeMap, io, path::PathBuf};

#[derive(Deserialize)]
struct ReviewCargoRequest {
    env: BTreeMap<String, String>,
    target: Option<PathBuf>,
    scratch: Option<PathBuf>,
}

/// Strip managed Cargo placement and keep an isolated test target supplied by the runner.
pub fn project(input: impl io::Read) -> Result<String, String> {
    let ReviewCargoRequest {
        mut env,
        target,
        scratch,
    } = serde_json::from_reader(input).map_err(|_| "invalid review launch environment")?;
    let target_keys = [
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_BUILD_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "PLANGRAPH_CARGO_TARGET_DIR",
        cargo_build_target::PIN_ENV,
    ];
    env.retain(|name, _| !target_keys.iter().any(|key| name.eq_ignore_ascii_case(key)));
    let sandboxed = scratch.is_some();
    if let Some(target) = target.or_else(|| scratch.map(|path| path.join("cargo-target"))) {
        let target = target.to_str().ok_or("review test target is not UTF-8")?;
        for key in ["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"] {
            env.insert(key.into(), target.into());
        }
        if sandboxed {
            env.insert("PLANGRAPH_CARGO_TARGET_DIR".into(), target.into());
        }
    }
    serde_json::to_string(&env).map_err(|error| error.to_string())
}
