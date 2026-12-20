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
    project_with(input, &|key| std::env::var(key).ok())
}

/// Use the executing host's build preferences without sampling a build mount.
fn project_with(
    input: impl io::Read,
    host: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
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
    let home = host("HOME")
        .or_else(|| host("USERPROFILE"))
        .or_else(|| env.get("HOME").cloned())
        .or_else(|| env.get("USERPROFILE").cloned())
        .map(PathBuf::from);
    let settings = home
        .as_ref()
        .and_then(|home| std::fs::read_to_string(home.join(crate::rust_build::HOST_FILE)).ok());
    let build = crate::rust_build::RustBuild::resolve(settings.as_deref(), &|key| {
        env.get(key).cloned().or_else(|| host(key))
    });
    env.insert("CARGO_INCREMENTAL".into(), build.incremental_flag().into());
    crate::compiler_cache::configure_launch(&mut env, home.as_deref(), host);
    serde_json::to_string(&env).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// Send a complete request through the command's JSON projection.
    fn reply(request: Value) -> Value {
        let request = request.to_string();
        serde_json::from_str(&project_with(request.as_bytes(), &|_| None).unwrap()).unwrap()
    }

    /// A targetless review drops both the Cargo paths and the placement pin.
    #[test]
    fn targetless_review_strips_inherited_placement() {
        let env = reply(json!({"env": {
            "cargo_target_dir": "/fixture/ambient",
            "CARGO_BUILD_BUILD_DIR": "/fixture/ambient",
            "CARGO_BUILD_TARGET_DIR": "/fixture/ambient",
            "PLANGRAPH_CARGO_TARGET_DIR": "/fixture/ambient",
            "PLANGRAPH_ADMITTED_CARGO_TARGET": "stale",
            "FIXTURE_OTHER": "kept"
        }}));
        assert_eq!(env["FIXTURE_OTHER"], "kept");
        for key in [
            "cargo_target_dir",
            "CARGO_BUILD_BUILD_DIR",
            "CARGO_BUILD_TARGET_DIR",
            "PLANGRAPH_CARGO_TARGET_DIR",
            "PLANGRAPH_ADMITTED_CARGO_TARGET",
        ] {
            assert!(env.get(key).is_none(), "{key}");
        }
    }

    /// Both a supplied target and a sandbox-derived target reach Cargo.
    #[test]
    fn review_target_and_scratch_project_distinct_target_fields() {
        let explicit = reply(json!({"env": {}, "target": "/fixture/explicit"}));
        let scratch = reply(json!({"env": {}, "scratch": "/fixture/scratch"}));
        let both = reply(json!({
            "env": {}, "target": "/fixture/explicit", "scratch": "/fixture/scratch"
        }));
        let scratch_target = std::path::Path::new("/fixture/scratch").join("cargo-target");
        for (env, target) in [
            (&explicit, json!("/fixture/explicit")),
            (&scratch, json!(scratch_target)),
            (&both, json!("/fixture/explicit")),
        ] {
            assert_eq!(env["CARGO_TARGET_DIR"], target);
            assert_eq!(env["CARGO_BUILD_BUILD_DIR"], target);
        }
        assert!(explicit.get("PLANGRAPH_CARGO_TARGET_DIR").is_none());
        assert_eq!(
            scratch["PLANGRAPH_CARGO_TARGET_DIR"],
            scratch["CARGO_TARGET_DIR"]
        );
        assert_eq!(both["PLANGRAPH_CARGO_TARGET_DIR"], both["CARGO_TARGET_DIR"]);
    }

    /// A blank cache setting discovers a usable wrapper and drops a missing one.
    #[test]
    #[cfg(unix)]
    fn review_launch_restores_compiler_cache_and_incremental_settings() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let bin = temp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let request = |cache, incremental| {
            json!({"env": {
                "HOME": home,
                "PATH": bin,
                "RUSTC_WRAPPER": "sccache",
                "SCCACHE_DIR": cache,
                "SCCACHE_CACHE_SIZE": "12G",
                "PLANGRAPH_RUST_BUILD_INCREMENTAL": incremental,
            }})
        };
        let unavailable = reply(request("", "false"));
        assert!(unavailable.get("RUSTC_WRAPPER").is_none());
        assert!(unavailable.get("SCCACHE_DIR").is_none());
        assert_eq!(unavailable["CARGO_INCREMENTAL"], "0");
        let mut stale = request("/fixture/stale-cache", "true");
        stale["env"]["RUSTC_WRAPPER"] = json!("missing-wrapper");
        stale["env"]["CI"] = json!("true");
        let stale = reply(stale);
        assert!(stale.get("RUSTC_WRAPPER").is_none());
        assert!(stale.get("SCCACHE_DIR").is_none());
        assert_eq!(stale["CARGO_INCREMENTAL"], "0");

        let wrapper = bin.join("sccache");
        crate::executable_test_support::write_private_executable(&wrapper, "#!/bin/sh\n");
        let discovered = reply(request("", "true"));
        assert_eq!(discovered["RUSTC_WRAPPER"], json!(wrapper));
        assert_eq!(
            discovered["SCCACHE_DIR"],
            json!(home.join(".cache/plangraph/sccache"))
        );
        assert_eq!(discovered["SCCACHE_CACHE_SIZE"], "12G");
        assert_eq!(discovered["CARGO_INCREMENTAL"], "1");

        let configured = reply(request("/fixture/cache", "false"));
        assert_eq!(configured["SCCACHE_DIR"], "/fixture/cache");
        assert_eq!(configured["CARGO_INCREMENTAL"], "0");
    }
}
