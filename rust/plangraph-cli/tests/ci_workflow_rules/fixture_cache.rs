use super::{step_named, steps, workflow};
use serde_json::json;

/// The fixture build restores the dependency cache of main (exact key, never saved by it) and builds with the same
/// stripped profile lines as every job that shares that cache; the pool runs stay cold.
#[test]
fn the_fixture_build_restores_the_dependency_cache_of_main_without_saving_it() {
    let wf = workflow();
    let job = &wf["jobs"]["postgres-fixtures-build"];
    assert_eq!(job["env"]["CARGO_PROFILE_DEV_DEBUG"], json!("0"));
    assert_eq!(job["env"]["CARGO_PROFILE_DEV_STRIP"], json!("debuginfo"));
    let restore = step_named(job, "Restore the dependency cache").expect("restore step");
    assert_eq!(restore["uses"], json!("actions/cache/restore@v4"));
    assert_eq!(restore["if"], json!("env.CI_SELF_HOSTED_RUN != '1'"));
    let select = wf["jobs"]["select"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|s| s["env"]["CACHE_KEY_RUST_DEV"].as_str())
        .expect("CACHE_KEY_RUST_DEV");
    assert_eq!(restore["with"]["key"].as_str(), Some(select));
    assert!(restore["with"].get("restore-keys").is_none());
    // The entry it reads is the one the push run of the rust job saves, built with the same profile lines.
    let rust = &wf["jobs"]["rust"];
    let saved = steps(rust)
        .into_iter()
        .find(|s| s["uses"] == "./.github/actions/cache-save")
        .expect("rust job saves the cache");
    assert_eq!(saved["with"]["key"], restore["with"]["key"]);
    for line in ["CARGO_PROFILE_DEV_DEBUG", "CARGO_PROFILE_DEV_STRIP"] {
        assert_eq!(rust["env"][line], job["env"][line], "{line}");
    }
    // The standalone locked builds stay in front of the archive.
    let build = step_named(job, "Build PostgreSQL fixture test archive").expect("build step");
    let command = build["with"]["command"].as_str().unwrap();
    assert!(
        command.contains("cargo build --locked -p pg-jail"),
        "{command}"
    );
    assert!(
        command.contains("cargo build --locked -p pg-spawnd --lib"),
        "{command}"
    );
    let all = steps(job);
    // The one save it may hold is the verified apt package files on main, which is not a dependency cache.
    let saves = |s: &serde_json::Value| {
        s["uses"]
            .as_str()
            .is_some_and(|u| u.contains("cache/save") || u.ends_with("cache-save"))
    };
    assert!(
        all.iter()
            .copied()
            .filter(|s| saves(s))
            .all(super::apt_cache::is_apt_package_cache),
        "the fixture build saves no dependency cache"
    );
}
