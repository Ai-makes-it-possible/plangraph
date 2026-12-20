//! Cargo environment and lease routing for spawner launches.
use crate::cargo_build_target::{self, Placement};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

type Environment = BTreeMap<String, String>;

#[derive(Deserialize)]
struct ReviewCargoRequest {
    env: Environment,
    target: Option<PathBuf>,
    scratch: Option<PathBuf>,
}

#[derive(Deserialize)]
struct LaunchCargoRequest {
    #[serde(flatten)]
    review: ReviewCargoRequest,
    role: String,
    probe_owned: bool,
    harness: String,
    work_dir: PathBuf,
    pin: Option<Placement>,
}

/// Strip managed Cargo placement and keep an isolated test target supplied by the runner.
pub fn project(input: impl io::Read) -> Result<String, String> {
    project_with(input, &|key| std::env::var(key).ok())
}

/// Return the child environment and a path only when the launch skips the shared Cargo lease.
pub fn project_launch(input: impl io::Read) -> Result<String, String> {
    let LaunchCargoRequest {
        mut review,
        role,
        probe_owned,
        harness,
        work_dir,
        pin,
    } = serde_json::from_reader(input).map_err(|_| "invalid Cargo launch environment")?;
    let host = |key: &str| std::env::var(key).ok();
    let (env, review_target) = if role == "review" && !probe_owned {
        if harness != "claude" {
            review.scratch = None;
        }
        let (env, target) = project_review(review, &host)?;
        let target = match target {
            Some(path) => path,
            None => std::path::absolute(work_dir)
                .map_err(|error| error.to_string())?
                .join("target"),
        };
        (env, Some(target))
    } else {
        review.target = review.target.filter(|_| role == "review");
        (project_shared(review, pin, &harness, &host)?, None)
    };
    serde_json::to_string(&(env, review_target)).map_err(|error| error.to_string())
}

/// Use the executing host's build preferences without sampling a build mount.
fn project_with(
    input: impl io::Read,
    host: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let request =
        serde_json::from_reader(input).map_err(|_| "invalid review launch environment")?;
    let (env, _) = project_review(request, host)?;
    serde_json::to_string(&env).map_err(|error| error.to_string())
}

/// Clean managed target settings and project the review harness's optional test target.
fn project_review(
    request: ReviewCargoRequest,
    host: &dyn Fn(&str) -> Option<String>,
) -> Result<(Environment, Option<PathBuf>), String> {
    let ReviewCargoRequest {
        mut env,
        target,
        scratch,
    } = request;
    let target_keys = [
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_BUILD_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "PLANGRAPH_CARGO_TARGET_DIR",
        cargo_build_target::PIN_ENV,
    ];
    env.retain(|name, _| !target_keys.iter().any(|key| name.eq_ignore_ascii_case(key)));
    let sandboxed = scratch.is_some();
    let target = target
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| scratch.map(|path| path.join("cargo-target")));
    if let Some(target) = target.as_deref() {
        let target = set_target(&mut env, target)?;
        if sandboxed {
            env.insert("PLANGRAPH_CARGO_TARGET_DIR".into(), target.into());
        }
    }
    configure_compiler(&mut env, None, host);
    Ok((env, target))
}

/// Render the admitted target for writers and probes using the existing placement resolver.
fn project_shared(
    request: ReviewCargoRequest,
    pin: Option<Placement>,
    harness: &str,
    host: &dyn Fn(&str) -> Option<String>,
) -> Result<Environment, String> {
    let mut env = request.env;
    let primary = match (request.target, pin) {
        (Some(target), _) => target,
        (None, Some(pin)) => {
            pin.revalidate().map_err(|error| error.to_string())?;
            env.insert(
                cargo_build_target::PIN_ENV.into(),
                serde_json::to_string(&pin).map_err(|error| error.to_string())?,
            );
            pin.primary
        }
        (None, None) => {
            cargo_build_target::preview_child()
                .map_err(|error| error.to_string())?
                .primary
        }
    };
    set_target(&mut env, &primary)?;
    // Claude's child allowlist includes incremental mode, but excludes resource settings.
    configure_compiler(&mut env, (harness != "claude").then_some(&primary), host);
    for key in [
        "RUSTC_WRAPPER",
        "SCCACHE_CACHE_SIZE",
        "SCCACHE_DIR",
        "CARGO_HOME",
        "PIP_CACHE_DIR",
        "npm_config_cache",
        "UV_CACHE_DIR",
        "TMPDIR",
    ] {
        if let Some(value) = host(key).filter(|value| !value.is_empty()) {
            env.insert(key.into(), value);
        }
    }
    Ok(env)
}

/// Keep the Cargo target and build directory aligned.
fn set_target<'a>(env: &mut Environment, target: &'a Path) -> Result<&'a str, String> {
    let target = target.to_str().ok_or("Cargo target is not UTF-8")?;
    for key in ["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"] {
        env.insert(key.into(), target.into());
    }
    Ok(target)
}

/// Apply the host compiler policy with resource settings for an admitted Cargo pool.
fn configure_compiler(
    env: &mut Environment,
    primary: Option<&Path>,
    host: &dyn Fn(&str) -> Option<String>,
) {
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
    if primary.is_some() {
        for line in build.env_lines(primary) {
            if let Some((name, value)) = line.split_once('=') {
                env.insert(name.into(), value.into());
            }
        }
    } else {
        env.insert("CARGO_INCREMENTAL".into(), build.incremental_flag().into());
    }
    crate::compiler_cache::configure_launch(env, home.as_deref(), host);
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
