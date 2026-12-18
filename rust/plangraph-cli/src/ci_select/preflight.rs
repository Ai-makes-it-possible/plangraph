//! Diagnostics and committed scrub range for local push preflight.

use pg_worker_core::{host_command, redact::redact};
use serde_json::Value;
use std::{path::Path, process::Command, time::Duration};

const MAIN: &str = "refs/remotes/origin/main";

/// Format a failed family with the best available command context and a scrubbed error.
pub(super) fn failure(input: &Value) -> String {
    let family = input["family"].as_str().unwrap_or("preflight");
    let status = if input["status"] == "INFRA" {
        "INFRA"
    } else {
        "FAIL"
    };
    let error = input["error"].as_str().unwrap_or("missing error detail");
    let commands = match input["command"].as_array() {
        Some(argv) => vec![argv.as_slice()],
        None => input["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|argv| argv.as_array().map(Vec::as_slice))
            .collect(),
    };
    let rendered: Vec<_> = commands
        .into_iter()
        .map(|argv| {
            argv.iter()
                .filter_map(Value::as_str)
                .map(|arg| {
                    if arg.chars().any(char::is_whitespace) {
                        format!("{arg:?}")
                    } else {
                        arg.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let command = input["command"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if rendered.is_empty() {
                "prepare family commands".to_owned()
            } else {
                rendered.join("; ")
            }
        });
    redact(&format!("{family}: {status}: {command}: {error}"))
}

/// Run one read-only Git query with replace objects disabled and the hook environment removed.
fn git(root: &Path, args: &[&str]) -> Result<Option<String>, String> {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .arg("--no-replace-objects")
        .args(args);
    let output = host_command::capture(&mut command, Duration::from_secs(30))
        .map_err(|error| format!("git {}: {error}", args.join(" ")))?;
    match output.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        )),
        Some(1) => Ok(None),
        _ => Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )),
    }
}

/// Use the upstream merge base for scrub only when the pushed range merges upstream history.
pub(super) fn scrub_base(root: &Path, base: &str, head: &str) -> Result<String, String> {
    if base == head {
        return Ok(base.to_owned());
    }
    let commit = |name| {
        git(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &format!("{name}^{{commit}}"),
            ],
        )
    };
    let Some(main) = commit(MAIN)? else {
        return Ok(base.to_owned());
    };
    let (Some(start), Some(tip)) = (commit(base)?, commit(head)?) else {
        return Ok(base.to_owned());
    };
    let Some(upstream) = git(root, &["merge-base", "--all", &main, &tip])? else {
        return Ok(base.to_owned());
    };
    if upstream.lines().count() != 1 || upstream == start {
        return Ok(base.to_owned());
    }
    let range = format!("{start}..{tip}");
    let upstream_history = format!("^{main}");
    let merges = git(
        root,
        &[
            "rev-list",
            "--min-parents=2",
            "--parents",
            &range,
            &upstream_history,
        ],
    )?
    .unwrap_or_default();
    for parent in merges
        .lines()
        .flat_map(|line| line.split_whitespace().skip(2))
    {
        if git(root, &["merge-base", "--is-ancestor", parent, &main])?.is_some() {
            return Ok(upstream);
        }
    }
    Ok(base.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty requested range has no upstream merge history to resolve.
    #[test]
    fn identical_range_keeps_base_without_an_upstream_query() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(scrub_base(root.path(), "HEAD", "HEAD").unwrap(), "HEAD");
        assert!(scrub_base(root.path(), "HEAD^", "HEAD").is_err());
    }
}

/// Build the supplemental shadow merge policy for normalized repository paths.
///
/// The Python shadow command compiles this expression before running its pure decision.
pub(super) fn merge_path_policy() -> String {
    let docs_map = pg_worker_core::writer_docs_map::path_pattern();
    format!(
        r"(?:{docs_map}|deploy/.*|\.filesize-.*|\.gitleaks.*|.*(?:allow|redact|auth).*|tools/(?:.*/)?[^/]*(?:gate|check|scrub|preflight|ci_|red_proof)[^/]*|tools/(?:.*/)?split/.*)"
    )
}

#[cfg(test)]
#[test]
fn shadow_merge_path_policy_covers_both_docs_map_layouts_and_previous_categories() {
    let policy = regex::Regex::new(&format!(r"\A{}\z", merge_path_policy())).unwrap();
    for path in [
        ".docs-map",
        "docs-map.d",
        "docs-map.d/policy",
        "docs-map.d/abc.map",
        "deploy/unit",
        ".filesize-baseline",
        ".gitleaks.toml",
        "configuration/allowlists/paths.json",
        "rust/x/redact/pattern.rs",
        "src/auth/session.rs",
        "tools/preflight.py",
        "tools/inner/check.py",
        "tools/tool/split/helper.py",
    ] {
        assert!(policy.is_match(path), "{path}");
    }
    for path in [
        "docs-map.d-other/policy",
        "src/example.rs",
        "tools/tool/splitter/helper.py",
    ] {
        assert!(!policy.is_match(path), "{path}");
    }
}

/// Resolve the shadow gate's required jobs before its effect-free decision.
///
/// Fragment policy paths need protected review. Legacy policy paths are still
/// recognized by the original shadow decision.
pub(super) fn shadow_required_policy(input: &Value) -> Result<Vec<&str>, String> {
    let fields = |name: &str| {
        input[name]
            .as_array()
            .ok_or_else(|| format!("shadow policy: missing {name}"))
    };
    for path in fields("paths")?.iter().filter_map(Value::as_str) {
        if path != ".docs-map" && pg_worker_core::writer_docs_map::is_policy_path(path) {
            return Err(format!("shadow policy: {path} requires protected review"));
        }
    }
    let mut required = vec!["ci-gate", "select"];
    for job in fields("always")? {
        required.push(job.as_str().ok_or("shadow policy: invalid always job")?);
    }
    for suite in fields("suites")? {
        let suite = suite.as_str().ok_or("shadow policy: invalid suite")?;
        if input["selected"][suite]
            .as_bool()
            .ok_or("shadow policy: invalid suite selection")?
        {
            required.push(suite);
        }
    }
    Ok(required)
}
