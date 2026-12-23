//! Git fixtures, and the environment and job outputs the workflow file binds for replayed steps.
use super::{step_named, workflow, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Values by the workflow expression that reads them.
pub(super) type Context = BTreeMap<String, String>;

/// Run git in a fixture repository and return its trimmed output.
pub(super) fn git(repo: &Path, args: &[&str]) -> String {
    let out = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

pub(super) fn write(path: &Path, text: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub(super) fn commit(repo: &Path, files: &[(&str, &str)]) -> String {
    for (path, text) in files {
        write(&repo.join(path), text);
    }
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "fixture"]);
    git(repo, &["rev-parse", "HEAD"])
}

fn context<'a>(pairs: impl IntoIterator<Item = (String, &'a str)>) -> Context {
    pairs
        .into_iter()
        .map(|(name, value)| (name, value.to_owned()))
        .collect()
}

/// What the runner fills for a run whose comparison base is `base`.
pub(super) fn runner(base: &str, temp: &Path) -> Context {
    let base_sha = "github.event.pull_request.base.sha || github.event.merge_group.base_sha || github.event.before";
    context([
        (base_sha.into(), base),
        ("github.token".into(), "fixture-token"),
        ("runner.temp".into(), temp.to_str().unwrap()),
        ("runner.os".into(), "Linux"),
        ("hashFiles('rust-toolchain.toml')".into(), "toolchain-hash"),
        (
            "hashFiles('rust/Cargo.lock', 'rust/Cargo.toml')".into(),
            "lock-hash",
        ),
        (
            "hashFiles('rust/worker/Cargo.lock', 'rust/worker/Cargo.toml', 'rust/worker-core/Cargo.toml', 'rust/pg-spawnd/Cargo.toml', 'rust/Cargo.lock', 'rust/Cargo.toml')".into(),
            "worker-hash",
        ),
    ])
}

/// `steps.<id>.outputs.*`, from what the step wrote to GITHUB_OUTPUT.
pub(super) fn step_outputs<'a>(
    id: &str,
    written: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Context {
    context(
        written
            .into_iter()
            .map(|(name, value)| (format!("steps.{id}.outputs.{name}"), value)),
    )
}

/// `needs.<job>.outputs.*`: the job's own output mapping over its step outputs.
pub(super) fn needs_outputs(job: &str, outputs: &Context) -> Context {
    context(
        outputs
            .iter()
            .map(|(name, value)| (format!("needs.{job}.outputs.{name}"), value.as_str())),
    )
}

/// The outputs a job declares, evaluated over its step outputs; an empty one is absent.
pub(super) fn job_outputs(job: &str, steps: &Context) -> Context {
    workflow()["jobs"][job]["outputs"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, value)| (name.clone(), expand(value.as_str().unwrap(), steps)))
        .filter(|(_, value)| !value.is_empty())
        .collect()
}

/// Replace each `${{ ... }}`; an expression the context cannot answer fails the fixture.
pub(super) fn expand(text: &str, context: &Context) -> String {
    let mut parts = text.split("${{");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (expression, rest) = part.split_once("}}").expect("closed expression");
        let expression = expression.trim();
        let value = context.get(expression).cloned();
        out += &value.unwrap_or_else(|| evaluate(expression, context));
        out += rest;
    }
    out
}

/// The `a || b`, `a != '' && 'b'` forms of the replayed bindings.
fn evaluate(expression: &str, context: &Context) -> String {
    let lookup = |name: &str| {
        context.get(name).cloned().unwrap_or_else(|| {
            // GitHub reads an output nothing declared or wrote as empty.
            let output = name.starts_with("steps.") || name.starts_with("needs.");
            assert!(output, "unbound workflow expression: {name}");
            String::new()
        })
    };
    let mut value = String::new();
    for alternative in expression.split(" || ") {
        for term in alternative.split(" && ") {
            value = if let Some(name) = term.strip_suffix(" != ''") {
                let set = !lookup(name).is_empty();
                if set {
                    "true".to_owned()
                } else {
                    String::new()
                }
            } else if let Some(literal) = term.strip_prefix('\'') {
                literal.trim_end_matches('\'').to_owned()
            } else {
                lookup(term)
            };
            if value.is_empty() {
                break;
            }
        }
        if !value.is_empty() {
            break;
        }
    }
    value
}

/// The environment the workflow's, the job's and the step's `env` blocks give the step's script.
pub(super) fn step_env(job: &str, name: &str, context: &Context) -> Context {
    env_of(&workflow(), job, name, context)
}

/// `step_env` over the given workflow, such as a changed copy of the real one.
pub(super) fn env_of(workflow: &Value, job: &str, name: &str, context: &Context) -> Context {
    let step = step_named(&workflow["jobs"][job], name).unwrap_or_else(|| panic!("{job}: {name}"));
    [
        &workflow["env"],
        &workflow["jobs"][job]["env"],
        &step["env"],
    ]
    .into_iter()
    .filter_map(|env| env.as_object())
    .flatten()
    .map(|(key, value)| (key.clone(), expand(value.as_str().expect(key), context)))
    .collect()
}
