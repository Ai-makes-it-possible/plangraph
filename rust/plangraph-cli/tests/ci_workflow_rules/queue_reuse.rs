//! A push to main of a commit that passed as a merge group starts no suites.
use super::bindings::{expand, job_outputs, needs_outputs, runner, step_env, step_outputs};
use super::tree_reuse::selector_replay::{self, SUITES};
use super::{jobs, json, step_named, steps, workflow, Command, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Jobs that are no test suite: the selection, the publisher, the policy guards, the README smoke and the gate.
const NOT_SUITES: [&str; 8] = [
    "select",
    "base-policy",
    "scrub",
    "file-size",
    "new-code-lang",
    "changelog-docs",
    "readme-clean",
    "ci-gate",
];
const PROOF: &str = "merge-group run 42 attempt 2";
const SELECT: &str = "Select test suites";
const MAIN: &str = "refs/heads/main";

/// The cache keys the selection step computes, by the name of its variable.
fn keys() -> BTreeMap<String, String> {
    let workflow = workflow();
    let env = &step_named(&workflow["jobs"]["select"], SELECT).unwrap()["env"];
    let context = runner("", Path::new(""));
    env.as_object()
        .unwrap()
        .iter()
        .filter(|(name, _)| name.starts_with("CACHE_KEY_"))
        .map(|(name, value)| (name.clone(), expand(value.as_str().unwrap(), &context)))
        .collect()
}

/// One page of the cache listing over `(ref, key)` entries.
fn page(caches: &[(&str, &str)]) -> String {
    let caches: Vec<_> = caches
        .iter()
        .map(|(at, key)| json!({"ref": at, "key": key}))
        .collect();
    json!({"actions_caches": caches}).to_string()
}

/// Every current key on main, over two pages as `gh api --paginate` writes them.
fn all_cached() -> String {
    let keys = keys();
    let caches: Vec<_> = keys.values().map(|key| (MAIN, key.as_str())).collect();
    let (first, second) = caches.split_at(2);
    page(first) + &page(second)
}

/// The passed merge-group run of the pushed commit; `@HEAD@` stands for that commit.
fn passed() -> Value {
    json!({"id": 42, "run_attempt": 2, "event": "merge_group", "head_sha": "@HEAD@",
        "status": "completed", "conclusion": "success", "path": ".github/workflows/tests.yml",
        "repository": {"id": 77}, "head_repository": {"id": 77}})
}

/// Replay the selection step for a source push and return its outputs and log; `None` makes a
/// listing fail as an API error does.
fn select(
    event: &str,
    head_ref: &str,
    runs: Option<&[Value]>,
    caches: Option<&str>,
) -> (BTreeMap<String, String>, String) {
    let source =
        std::fs::read_to_string(super::root().join(".github/workflows/tests.yml")).unwrap();
    let mut env = keys();
    if let Some(runs) = runs {
        env.insert("RUNS".into(), json!({"workflow_runs": runs}).to_string());
    }
    if let Some(caches) = caches {
        env.insert("CACHES".into(), caches.into());
    }
    let env: Vec<_> = env.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    let (mut outputs, log) = selector_replay::replay_with(
        &selector_replay::selector(&source),
        Path::new(env!("CARGO_BIN_EXE_plangraph")),
        event,
        head_ref,
        "src/tool.py",
        &env,
    );
    outputs.remove("base");
    let written = outputs.iter().map(|(n, v)| (n.as_str(), v.as_str()));
    (job_outputs("select", &step_outputs("sel", written)), log)
}

/// Whether a top-level conjunct of the condition requires a flag the selection set to false.
/// A parenthesized group decides nothing here, and an alternative beside the conjuncts refuses.
fn skipped(condition: &str, outputs: &BTreeMap<String, String>) -> bool {
    let inner = condition.strip_prefix("${{");
    let inner = inner.and_then(|text| text.strip_suffix("}}"));
    let condition = inner.unwrap_or(condition);
    // Parentheses and operators inside a string literal are text, not structure.
    let mut quoted = false;
    let masked = condition.chars().map(|c| {
        quoted ^= c == '\'';
        if quoted && "()&|".contains(c) {
            '_'
        } else {
            c
        }
    });
    // The conjuncts outside every parenthesis; a group stays whole within its conjunct.
    let masked: String = masked.collect();
    let (mut depth, mut top, mut parts) = (0, String::new(), vec![String::new()]);
    for c in masked.chars() {
        depth += i32::from(c == '(') - i32::from(c == ')');
        if depth == 0 && c != ')' {
            top.push(c);
        }
        match c {
            '&' if depth == 0 && parts.last().is_some_and(|part| part.ends_with('&')) => {
                parts.last_mut().unwrap().pop();
                parts.push(String::new());
            }
            _ => parts.last_mut().unwrap().push(c),
        }
    }
    let off = |alternative: &str| {
        alternative
            .trim()
            .strip_prefix("needs.select.outputs.")
            .and_then(|part| part.strip_suffix(" == 'true'"))
            .and_then(|flag| outputs.get(flag))
            .is_some_and(|value| value == "false")
    };
    // A part is off when it is a false flag, or a group of alternatives that are all false flags.
    !top.contains("||")
        && parts.iter().any(|part| {
            let part = part.trim();
            match part
                .strip_prefix('(')
                .and_then(|part| part.strip_suffix(')'))
            {
                Some(group) => group.split("||").all(off),
                None => off(part),
            }
        })
}

/// Replay ci-gate's verdict and summary line over a push whose suites were all skipped.
fn gate(outputs: &BTreeMap<String, String>) -> String {
    let workflow = workflow();
    let step = step_named(&workflow["jobs"]["ci-gate"], "Gate").unwrap();
    let mut needs = json!({"select": {"result": "success", "outputs": outputs}});
    for id in workflow["jobs"]["ci-gate"]["needs"].as_array().unwrap() {
        let id = id.as_str().unwrap();
        if id != "select" {
            let result = if NOT_SUITES.contains(&id) {
                "success"
            } else {
                "skipped"
            };
            needs[id] = json!({"result": result});
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let summary = dir.path().join("summary");
    let result = Command::new("bash")
        .args(["-ec", step["run"].as_str().unwrap()])
        .current_dir(dir.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("CI_BASE_POLICY", env!("CARGO_BIN_EXE_plangraph"))
        .env("NEEDS_JSON", needs.to_string())
        .env("EVENT", "push")
        .env("BASE_SHA", "a".repeat(40))
        .env("HEAD_SHA", "")
        .env("PR_BASE_REF", "")
        .env("PR_HEAD_REF", "main")
        .env("PR_LABELS", "[]")
        .env("SELECT_RESULT", "success")
        .env("SELECT_TREE_GUARD_MODE", &outputs["tree-guard-mode"])
        .env("SELECT_DOCS_ONLY_HEAD", "")
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    // The line is the workflow's own, so it needs nothing from the base commit's binary.
    let name = "Name the merge-group run this push relies on";
    let step = step_named(&workflow["jobs"]["ci-gate"], name).unwrap();
    assert_eq!(
        step["if"],
        "${{ github.event_name == 'push' && startsWith(needs.select.outputs.evidence, 'merge-group run ') }}"
    );
    let result = Command::new("bash")
        .args(["-ec", step["run"].as_str().unwrap()])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GITHUB_STEP_SUMMARY", &summary)
        .envs(step_env("ci-gate", name, &needs_outputs("select", outputs)))
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    std::fs::read_to_string(summary).unwrap()
}

/// The proven push skips every suite job, and the green gate names the run it relies on.
#[test]
fn a_push_of_a_passed_merge_group_commit_skips_every_suite_and_the_gate_names_the_run() {
    let (outputs, log) = select("push", "main", Some(&[passed()]), Some(&all_cached()));
    assert!(!log.contains("skips no suite"), "{log}");
    for flag in SUITES.into_iter().chain(["full"]) {
        assert_eq!(outputs[flag], "false", "{outputs:?}");
    }
    assert_eq!(outputs["tested"], "true");
    assert_eq!(outputs["evidence"], PROOF);
    let workflow = workflow();
    for (id, job) in jobs(&workflow) {
        if !NOT_SUITES.contains(&id.as_str()) {
            let condition = job["if"].as_str().unwrap();
            assert!(skipped(condition, &outputs), "{id} still runs: {condition}");
        }
    }
    // A parenthesis inside a string opens no group that could hide an alternative.
    let hidden = "needs.select.outputs.rust == 'true' && contains(github.ref, '(x') || true";
    assert!(!skipped(hidden, &outputs));
    // A group is off only when each of its alternatives is a false flag.
    let off = "!cancelled() && (needs.select.outputs.rust == 'true' || needs.select.outputs.ui == 'true')";
    assert!(skipped(off, &outputs));
    let open = "!cancelled() && (needs.select.outputs.rust == 'true' || github.ref == 'x')";
    assert!(!skipped(open, &outputs));
    let literal = "needs.select.outputs.rust == 'true' && github.ref != '(a || b)'";
    assert!(skipped(literal, &outputs));
    let wrapped = "${{ !cancelled() && needs.select.outputs.rust == 'true' }}";
    assert!(skipped(wrapped, &outputs));
    let either = "${{ !cancelled() || needs.select.outputs.rust == 'true' }}";
    assert!(!skipped(either, &outputs));
    let summary = gate(&outputs);
    assert!(summary.contains(PROOF), "{summary}");
}

/// No passed run of this commit, repository and workflow, or no answer, selects as before.
#[test]
fn a_push_without_a_passed_merge_group_run_selects_as_before() {
    let cached = all_cached();
    let select =
        |head_ref: &str, runs: Option<&[Value]>| select("push", head_ref, runs, Some(&cached)).0;
    let ordinary = select("main", Some(&[]));
    assert_eq!(ordinary["pytest"], "true", "{ordinary:?}");
    assert!(!ordinary.contains_key("tested"), "{ordinary:?}");
    let changed = |field: &str, value: Value| {
        let mut run = passed();
        *run.pointer_mut(field).unwrap() = value;
        run
    };
    let mut newer_failure = changed("/conclusion", json!("failure"));
    newer_failure["id"] = json!(43);
    for (case, runs) in [
        ("unfinished", vec![changed("/status", json!("in_progress"))]),
        ("failed", vec![changed("/conclusion", json!("failure"))]),
        (
            "cancelled",
            vec![changed("/conclusion", json!("cancelled"))],
        ),
        ("newer failure", vec![passed(), newer_failure]),
        (
            "other event",
            vec![changed("/event", json!("pull_request"))],
        ),
        (
            "other commit",
            vec![changed("/head_sha", json!("b".repeat(40)))],
        ),
        (
            "other repository",
            vec![changed("/repository/id", json!(78))],
        ),
        ("fork head", vec![changed("/head_repository/id", json!(78))]),
        (
            "other workflow",
            vec![changed("/path", json!(".github/workflows/other.yml"))],
        ),
    ] {
        assert_eq!(select("main", Some(&runs)), ordinary, "{case}");
    }
    assert_eq!(select("main", None), ordinary, "API error");
    assert_eq!(
        select("feature", Some(&[passed()]))["pytest"],
        "true",
        "a push of another branch"
    );
}

/// A passed push keeps its suites, and names the key, while main lacks one current cache.
#[test]
fn a_push_runs_its_suites_while_main_lacks_a_current_cache() {
    let ordinary = select("push", "main", Some(&[]), Some(&all_cached())).0;
    let keys = keys();
    assert_eq!(keys.len(), 5, "{keys:?}");
    let without = |lacking: &str, instead: Option<(&str, &str)>| {
        let mut caches: Vec<_> = keys
            .values()
            .filter(|key| *key != lacking)
            .map(|key| (MAIN, key.as_str()))
            .collect();
        caches.extend(instead);
        let (outputs, log) = select("push", "main", Some(&[passed()]), Some(&page(&caches)));
        assert_eq!(outputs, ordinary, "{lacking} {instead:?}");
        let named = format!("main has no cache for {lacking}\n");
        assert!(log.contains(&named), "{lacking} {instead:?}: {log}");
    };
    for lacking in keys.values() {
        without(lacking, None);
    }
    let dev = keys["CACHE_KEY_RUST_DEV"].as_str();
    let old_lock = dev.replace("lock-hash", "old-hash");
    assert_ne!(old_lock, dev);
    without(dev, Some(("refs/pull/1/merge", dev)));
    without(dev, Some((MAIN, &old_lock)));
    without(dev, Some((MAIN, &format!("{dev}-newer"))));
}

/// A listing that cannot be read, or holds nothing, leaves every key missing.
#[test]
fn a_push_runs_its_suites_when_the_cache_list_is_unreadable_or_empty() {
    let ordinary = select("push", "main", Some(&[]), Some(&all_cached())).0;
    let truncated = all_cached() + "{\"actions_caches\": [";
    for (case, caches) in [
        ("API error", None),
        ("empty list", Some(page(&[]))),
        ("no list", Some(json!({"message": "Not Found"}).to_string())),
        ("not JSON", Some("<html>".to_owned())),
        ("truncated page", Some(truncated)),
    ] {
        let (outputs, log) = select("push", "main", Some(&[passed()]), caches.as_deref());
        assert_eq!(outputs, ordinary, "{case}");
        for key in keys().values() {
            assert!(log.contains(key.as_str()), "{case}: {key}: {log}");
        }
    }
}

/// Jobs that share the dependency cache build it with one profile: another profile compiles every dependency again.
#[test]
fn every_job_of_the_dependency_cache_builds_without_debug_lines() {
    let workflow = workflow();
    let mut sharing = BTreeSet::new();
    for (id, job) in jobs(&workflow) {
        let shares = steps(job).iter().any(|step| {
            let key = step["with"]["key"].as_str();
            key.is_some_and(|key| key.starts_with("rust-deps-"))
        });
        if shares {
            assert_eq!(job["env"]["CARGO_PROFILE_DEV_DEBUG"], "0", "{id}");
            assert_eq!(job["env"]["CARGO_PROFILE_DEV_STRIP"], "debuginfo", "{id}");
            sharing.insert(id.as_str());
        }
    }
    assert!(sharing.contains("rust") && sharing.len() > 1, "{sharing:?}");
}

/// The keys the selection checks are the ones the Rust jobs restore and save.
#[test]
fn the_checked_keys_are_the_keys_of_the_cache_steps() {
    let workflow = workflow();
    let env = &step_named(&workflow["jobs"]["select"], SELECT).unwrap()["env"];
    let checked: BTreeSet<&str> = env
        .as_object()
        .unwrap()
        .iter()
        .filter(|(name, _)| name.starts_with("CACHE_KEY_"))
        .map(|(_, value)| value.as_str().unwrap())
        .collect();
    let mut saved = BTreeSet::new();
    for (id, job) in jobs(&workflow) {
        // The Windows jobs key caches of their own runner; the worker guard's cache is not checked.
        if id.starts_with("rust-windows") || id == "rust-worker-guard" {
            continue;
        }
        let mut own = None;
        for step in steps(job) {
            let key = step["with"]["key"].as_str();
            if let Some(key) = key.filter(|key| key.starts_with("rust-")) {
                assert_eq!(*own.get_or_insert(key), key, "{id}: a job uses one key");
                assert!(checked.contains(key), "{id}: {key}");
                if step["uses"] == "./.github/actions/cache-save" {
                    saved.insert(key);
                }
            }
        }
    }
    assert_eq!(saved, checked);
    // A composite action cannot alias the workflow, so its copy is compared.
    let helper = super::root().join(".github/actions/fleet-helper/action.yml");
    let helper = std::fs::read_to_string(helper).unwrap();
    let rust = env["CACHE_KEY_RUST"].as_str().unwrap();
    assert!(helper.contains(&format!("key: {rust}\n")), "{rust}");
}

/// The publisher reads no selection output, so a push that skips the suites still publishes.
#[test]
fn the_publisher_runs_on_main_whatever_the_selection_says() {
    let workflow = workflow();
    let publisher = &workflow["jobs"]["base-policy"];
    assert_eq!(publisher["needs"], "select");
    assert!(!publisher.to_string().contains("needs.select.outputs"));
}
