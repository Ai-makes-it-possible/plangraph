//! Chromium provisioning of the job `browser`: an exact cache hit downloads nothing, and every
//! download and retry stays in its own bounded step before the timed tests.
use super::{step_named, steps, workflow};
use serde_json::{json, Value};

const RESTORE: &str = "Restore Playwright browser cache";
const INSTALL: &str = "Install Chromium";
const SAVE: &str = "Save Playwright browser cache";
const TESTS: &str = "browser tests";
/// Holds on a cold cache only: the cache action answers `true` for an exact key hit.
const CACHE_MISS: &str = "steps.playwright-cache.outputs.cache-hit != 'true'";

fn browser() -> Value {
    workflow()["jobs"]["browser"].clone()
}

fn step<'a>(job: &'a Value, name: &str) -> &'a Value {
    step_named(job, name).unwrap_or_else(|| panic!("no step {name}"))
}

fn position(job: &Value, name: &str) -> usize {
    steps(job)
        .iter()
        .position(|step| step["name"] == name)
        .unwrap_or_else(|| panic!("no step {name}"))
}

#[test]
fn browser_chromium_cache_hit_skips_installer() {
    let job = browser();
    assert_eq!(step(&job, INSTALL)["if"], json!(CACHE_MISS));
    let (restore, save) = (step(&job, RESTORE), step(&job, SAVE));
    assert_eq!(restore["id"], json!("playwright-cache"));
    assert_eq!(save["if"], json!(CACHE_MISS));
    // A partial restore would leave another version's browser behind, so there are no fallback keys.
    assert!(restore["with"]["restore-keys"].is_null());
    assert_eq!(save["with"], restore["with"]);
}

#[test]
fn browser_chromium_provisioning_is_independent_of_tests() {
    let job = browser();
    assert!(position(&job, RESTORE) < position(&job, INSTALL));
    assert_eq!(position(&job, INSTALL) + 1, position(&job, SAVE));
    assert!(position(&job, SAVE) < position(&job, TESTS));

    let install = step(&job, INSTALL);
    let text = install["with"]["command"].as_str().unwrap();
    assert!(text.contains("for try in 1 2 3"), "{text}");
    assert!(text.trim_end().ends_with("exit 1"), "{text}");
    assert!(install["continue-on-error"].is_null());

    let tests = step(&job, TESTS);
    assert_eq!(tests["with"]["seconds"], json!(585));
    assert_eq!(
        tests["with"]["command"],
        json!(concat!(
            "python -m pytest -q tests/browser -m browser\n",
            "echo \"PAGE_PROBE_STARTED=$EPOCHSECONDS\" >> \"$GITHUB_ENV\"\n"
        ))
    );
    assert!(tests["if"].is_null() && tests["continue-on-error"].is_null());

    for name in [INSTALL, TESTS] {
        let text = step(&job, name)["with"]["command"].as_str().unwrap();
        assert!(!text.contains("apt"), "{name}: {text}");
    }
    for name in ["Install test deps", TESTS] {
        let text = step(&job, name)["with"]["command"].as_str().unwrap();
        assert!(!text.contains("playwright install"), "{name}: {text}");
    }
}
