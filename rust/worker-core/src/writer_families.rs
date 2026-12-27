//! Writer families of a commit range, read from its `Writer`/`Hand-Edit` trailers: the one
//! exclusion set every review of that range must avoid (rule 3.58 (1)). Shared by
//! `plangraph review` and the native writer's in-session review.
use crate::git::git_bytes;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::io::{Seek, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type GitLogReader<'a> = dyn Fn(&[&str]) -> Result<Vec<u8>, String> + 'a;

/// Python interpreter command shared by every adapter to the Python helpers.
/// `src_root` (a checkout holding `src/plangraph`) is put on `PYTHONPATH` when it exists.
pub fn python_command(src_root: Option<&Path>) -> Command {
    let mut cmd = Command::new(
        std::env::var_os("PG_SPAWND_PYTHON")
            .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into()),
    );
    if let Some(src) = src_root
        .map(|root| root.join("src"))
        .filter(|s| s.join("plangraph").is_dir())
    {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let existing = std::env::var("PYTHONPATH").unwrap_or_default();
        let joined = if existing.is_empty() {
            src.display().to_string()
        } else {
            format!("{}{sep}{existing}", src.display())
        };
        cmd.env("PYTHONPATH", joined);
    }
    cmd
}

/// Run `code` with `python`, feeding `payload` on stdin; returns stdout. `what` names the
/// helper in refusals.
fn run_python(
    python: &dyn Fn() -> Command,
    code: &str,
    payload: Vec<u8>,
    what: &str,
) -> Result<Vec<u8>, String> {
    let mut stdin =
        tempfile::tempfile().map_err(|error| format!("refused: {what} stdin: {error}"))?;
    stdin
        .write_all(&payload)
        .and_then(|_| stdin.rewind())
        .map_err(|error| format!("refused: {what} stdin: {error}"))?;
    let mut command = python();
    command.args(["-c", code]).stdin(Stdio::from(stdin));
    let deadline = Instant::now() + Duration::from_secs(30);
    let out = crate::host_command::capture_with_stdin(&mut command, deadline)
        .map_err(|error| format!("refused: {what} failed: {error}"))?;
    if !out.status.success() {
        let diagnostic = crate::redact::redact(String::from_utf8_lossy(&out.stderr).trim());
        return Err(format!(
            "refused: {what} failed ({}): {diagnostic}",
            out.status
        ));
    }
    Ok(out.stdout)
}

#[cfg(unix)]
#[test]
fn failed_review_helper_retains_redacted_stderr() {
    let helper = || {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo 'ImportError: missing fixture module' >&2; echo 'API_TOKEN=fixture_token_value' >&2; exit 2"]);
        command
    };
    let error = run_python(&helper, "", Vec::new(), "family table").unwrap_err();
    assert!(
        error.contains("ImportError: missing fixture module"),
        "{error}"
    );
    assert!(error.contains("API_TOKEN=[REDACTED]"), "{error}");
    assert!(!error.contains("fixture_token_value"), "{error}");
}

/// The versioned review brief (`plangraph.review.prompt.render_brief("review", context,
/// rules=rules)`): its fixed prefix, then `rules`, then the item-context block for the fields
/// `context` names.
pub fn render_review_brief(
    context: &Value,
    rules: &str,
    python: &dyn Fn() -> Command,
) -> Result<String, String> {
    const CODE: &str = "import json, sys; from plangraph.review.prompt import render_brief; a = json.load(sys.stdin); sys.stdout.write(render_brief('review', a['context'], rules=a['rules']))";
    let payload = serde_json::to_vec(&serde_json::json!({"context": context, "rules": rules}))
        .map_err(|e| format!("serialize brief context: {e}"))?;
    let out = run_python(python, CODE, payload, "review brief")?;
    String::from_utf8(out).map_err(|e| format!("refused: review brief output: {e}"))
}

/// Map each text to its model family through `plangraph.review.family.model_family`,
/// the one name-to-family table; `None` means unknown or ambiguous.
fn resolve_families(
    texts: &BTreeSet<String>,
    python: &dyn Fn() -> Command,
) -> Result<HashMap<String, Option<String>>, String> {
    const CODE: &str = "import json, sys; from plangraph.review.family import model_family; print(json.dumps({t: model_family(t) for t in json.load(sys.stdin)}))";
    let payload = serde_json::to_vec(&texts.iter().collect::<Vec<_>>())
        .map_err(|e| format!("serialize family texts: {e}"))?;
    let out = run_python(python, CODE, payload, "family table")?;
    let parsed: Value =
        serde_json::from_slice(&out).map_err(|e| format!("refused: family table output: {e}"))?;
    Ok(parsed
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_str().map(str::to_owned)))
                .collect()
        })
        .unwrap_or_default())
}

fn is_non_family_hand_edit(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.starts_with("changelog")
        || lower.starts_with("docs")
        || lower.starts_with("status")
        || lower.starts_with("rebase")
        || lower.starts_with("merge")
}

/// One commit's attribution strings, before they are mapped to families.
struct CommitText {
    sha: String,
    writers: Vec<String>,
    hand_edits: Vec<String>,
    fallback: Vec<String>,
    author: String,
    merge: bool,
}

const SPAWNER_RUN: &str = " spawner run";

/// Render the attribution requested in a feeder brief.
pub fn spawner_writer_trailer(harness: &str, model: &str, leg: &str) -> String {
    let with_leg = format!("{harness}/{model} ({leg}{SPAWNER_RUN})");
    if writer_model(&with_leg).is_some() {
        format!("Writer: {with_leg}")
    } else {
        format!("Writer: {harness}/{model}")
    }
}

/// The model is a single token. A run identifier and its label carry no authorship.
fn writer_model(value: &str) -> Option<&str> {
    let mut words = value.splitn(3, ' ');
    let model = words.next()?;
    let mut components = model.rsplit('/');
    let name = components.next()?;
    if !crate::writer_publish::valid_writer_model(name)
        || components.any(|prefix| {
            let claude_harness = prefix == "claude" && name.starts_with("claude-");
            !claude_harness
                && (!crate::writer_publish::valid_writer_model(prefix) || model_label(prefix))
        })
    {
        return None;
    }
    if let Some(leg) = value
        .strip_prefix(model)
        .and_then(|tail| tail.strip_prefix(" ("))
        .and_then(|tail| tail.strip_suffix(')'))
        .and_then(|label| label.strip_suffix(SPAWNER_RUN))
    {
        let harness = model.split_once('/')?.0;
        let leg_model = leg
            .strip_prefix(harness)
            .and_then(|tail| tail.strip_prefix('-'))
            .unwrap_or(leg);
        return (label_token(leg)
            && (!model_label(leg)
                || without_effort(leg).eq_ignore_ascii_case(without_effort(name))
                || without_effort(leg_model).eq_ignore_ascii_case(without_effort(name))))
        .then_some(model);
    }
    let run = words.next();
    let note = words.next();
    if run.is_some_and(|run| !matches!(run, "low" | "medium" | "high" | "xhigh") && !writer_id(run))
        || note.is_some_and(|note| {
            !run.is_some_and(writer_id)
                || !note
                    .strip_prefix('(')
                    .and_then(|note| note.strip_suffix(')'))
                    .is_some_and(|label| {
                        matches!(label, "codex" | "claude")
                            || session_label(label.strip_suffix(" hand edit").unwrap_or(label))
                    })
        })
    {
        return None;
    }
    Some(model)
}

fn without_effort(model: &str) -> &str {
    model
        .rsplit_once('-')
        .filter(|(_, effort)| matches!(*effort, "low" | "medium" | "high" | "xhigh"))
        .map_or(model, |(model, _)| model)
}

fn label_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._".contains(&byte))
}

/// Catalog model names and their stems are reserved in otherwise free-form run labels.
fn model_label(value: &str) -> bool {
    static STEMS: std::sync::LazyLock<BTreeSet<String>> = std::sync::LazyLock::new(|| {
        let catalog: Value =
            serde_json::from_str(include_str!("../../../catalog/ai-registry.json"))
                .expect("shipped model catalog is JSON");
        catalog["models"]
            .as_object()
            .expect("catalog models")
            .keys()
            .map(|model| {
                let name = model.rsplit('/').next().unwrap_or(model);
                name.split(['-', '.', '_'])
                    .next()
                    .unwrap_or(name)
                    .to_ascii_lowercase()
            })
            .collect()
    });
    let lower = value.to_ascii_lowercase();
    lower.match_indices(['-', '.', '_']).any(|(index, _)| {
        let (prefix, _) = lower.split_at(index);
        prefix
            .rsplit(['-', '.', '_'])
            .next()
            .is_some_and(|stem| STEMS.contains(stem))
    }) || STEMS.contains(&lower) && lower.bytes().any(|byte| byte.is_ascii_digit())
}

fn writer_id(value: &str) -> bool {
    crate::run::record::valid_run_id(value)
        || ["session_", "ses_"].iter().any(|prefix| {
            value.strip_prefix(prefix).is_some_and(|tail| {
                !tail.is_empty() && tail.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
        })
        || (value.len() == 36
            && value.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            }))
        || session_label(value)
}

fn session_label(value: &str) -> bool {
    value.rsplit_once('-').is_some_and(|(label, number)| {
        !model_label(value)
            && !label.is_empty()
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            && number.len() >= 4
            && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

fn short(sha: &str) -> &str {
    &sha[..12.min(sha.len())]
}

/// The keeper family of each name (`plangraph.planner.seats.seat_family`: claude and anthropic
/// are one, gpt and openai are one), keyed by the name as given. This is the one reader of the
/// keeper family table for callers that only hold family names (the router's GO row).
pub fn keeper_families(
    names: &[String],
    python: &dyn Fn() -> Command,
) -> Result<HashMap<String, String>, String> {
    Ok(keeper_family_table(names, python)?.canonical)
}

/// Canonical name lookup and the registered families, from the same keeper table.
#[derive(serde::Deserialize)]
pub struct KeeperFamilyTable {
    pub canonical: HashMap<String, String>,
    pub registered: BTreeSet<String>,
}

pub fn keeper_family_table(
    names: &[String],
    python: &dyn Fn() -> Command,
) -> Result<KeeperFamilyTable, String> {
    let code = "import json, sys\nfrom plangraph.planner.seats import seat_family\n\
                from plangraph.review.family import FAMILIES\n\
                print(json.dumps({'canonical': {n: seat_family(n) for n in json.load(sys.stdin)},\n\
                                  'registered': [family for _, family in FAMILIES]}))";
    let payload = serde_json::to_vec(names).map_err(|e| format!("refused: {e}"))?;
    let out = run_python(python, code, payload, "keeper family table")?;
    serde_json::from_slice(&out)
        .map_err(|e| format!("refused: keeper family table unreadable: {e}"))
}

/// Every writer family of `base..head`: the canonical families of the `Writer` and `Hand-Edit`
/// trailers of each commit, else of its other attribution lines and author. `leg_models` are
/// models that wrote without a trailer (a native writer's served model); their families join
/// the result and an unknown one is refused. `python` starts the interpreter that holds
/// `plangraph.review.family`. This is the one reader of the review exclusion set.
pub fn writer_families(
    repo: &Path,
    base_sha: &str,
    head_sha: &str,
    leg_models: &[&str],
    python: &dyn Fn() -> Command,
) -> Result<Vec<String>, String> {
    let read = commit_families(repo, base_sha, head_sha, leg_models, python)?;
    let all: BTreeSet<String> = read
        .models
        .into_iter()
        .chain(
            read.per_commit
                .into_iter()
                .flat_map(|(_, families)| families),
        )
        .collect();
    Ok(all.into_iter().collect())
}

/// The writer families of every commit of a range, one set per commit (log order), and the
/// families of the `leg_models`.
pub struct RangeFamilies {
    pub per_commit: Vec<(String, BTreeSet<String>)>,
    pub models: BTreeSet<String>,
}

/// Per-commit form of [`writer_families`]: the same reading rules, kept per commit so a review can
/// give each writer-family group its own seat. A merge with ordinary commits around it, or a commit
/// with nothing resolvable, has an empty set; a range where nothing resolves at all is refused here, once, for every caller.
pub fn commit_families(
    repo: &Path,
    base_sha: &str,
    head_sha: &str,
    leg_models: &[&str],
    python: &dyn Fn() -> Command,
) -> Result<RangeFamilies, String> {
    let range = format!("{base_sha}..{head_sha}");
    let attribution = read_commit_families(&[&range], leg_models, python, &|args| {
        git_bytes(repo, args).map_err(|e| e.to_string())
    })?;
    if attribution.per_commit.is_empty() {
        return Err(format!(
            "refused: no commits found in {}..{}",
            short(base_sha),
            short(head_sha)
        ));
    }
    if attribution.models.is_empty()
        && attribution
            .per_commit
            .iter()
            .all(|(_, families)| families.is_empty())
    {
        return Err(format!(
            "refused: could not determine any writer family from trailers/authors in {}..{}",
            short(base_sha),
            short(head_sha)
        ));
    }
    Ok(attribution)
}

/// Attribute the named commits through the caller's replay Git reader.
/// Mechanical merges may have no writer family.
pub fn delta_commit_families(
    commits: &[String],
    python: &dyn Fn() -> Command,
    read_log: &GitLogReader<'_>,
) -> Result<RangeFamilies, String> {
    if commits.is_empty()
        || commits
            .iter()
            .any(|sha| sha.len() != 40 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err("refused: train delta must name full commit SHAs".into());
    }
    let mut revs = vec!["--no-walk"];
    revs.extend(commits.iter().map(String::as_str));
    revs.push("--");
    read_commit_families(&revs, &[], python, read_log)
}

fn read_commit_families(
    revs: &[&str],
    leg_models: &[&str],
    python: &dyn Fn() -> Command,
    read_log: &GitLogReader<'_>,
) -> Result<RangeFamilies, String> {
    // Merge commits are read too: their Writer trailers name who resolved the merge.
    let format = "--format=%H%n%P%n%an%n%ae%n%(trailers:unfold,separator=%x0a)";
    let mut args = vec!["log", "-z", format];
    args.extend_from_slice(revs);
    let raw = read_log(&args)?;
    if raw.is_empty() {
        return Ok(RangeFamilies {
            per_commit: Vec::new(),
            models: BTreeSet::new(),
        });
    }

    let mut commits = Vec::new();
    for chunk in raw.split(|&b| b == 0).filter(|c| !c.is_empty()) {
        let text = String::from_utf8_lossy(chunk);
        let mut lines = text.splitn(5, '\n');
        let sha = lines.next().unwrap_or("").trim().to_owned();
        let merge = lines.next().unwrap_or("").split_whitespace().count() > 1;
        let name = lines.next().unwrap_or("").trim();
        let email = lines.next().unwrap_or("").trim();
        let mut commit = CommitText {
            sha,
            writers: Vec::new(),
            hand_edits: Vec::new(),
            fallback: Vec::new(),
            author: format!("{name} {email}"),
            merge,
        };
        for line in lines.next().unwrap_or("").lines() {
            let Some((key, val)) = line.trim().split_once(':') else {
                continue;
            };
            let val = val.trim().to_owned();
            match key.trim().to_ascii_lowercase().as_str() {
                "writer" => {
                    let model = writer_model(&val).ok_or_else(|| {
                        format!(
                            "refused: malformed Writer trailer on {}",
                            short(&commit.sha)
                        )
                    })?;
                    commit.writers.push(model.to_owned());
                }
                "hand-edit" => commit.hand_edits.push(val),
                "author" | "co-authored-by" | "signed-off-by" => commit.fallback.push(val),
                _ => {}
            }
        }
        commits.push(commit);
    }

    let texts: BTreeSet<String> = commits
        .iter()
        .flat_map(|c| {
            c.writers
                .iter()
                .chain(&c.hand_edits)
                .chain(&c.fallback)
                .chain(std::iter::once(&c.author))
        })
        .cloned()
        .collect();
    let texts: BTreeSet<String> = texts
        .into_iter()
        .chain(leg_models.iter().map(|m| (*m).to_owned()))
        .collect();
    let table = resolve_families(&texts, python)?;
    let family_of = |text: &str| table.get(text).cloned().flatten();

    let has_ordinary = commits.iter().any(|c| !c.merge);
    let mut models = BTreeSet::new();
    for model in leg_models {
        match family_of(model) {
            Some(f) => {
                models.insert(f);
            }
            None => return Err(format!("refused: unknown writer family of model {model}")),
        }
    }
    let mut per_commit = Vec::new();
    for c in &commits {
        let mut families = BTreeSet::new();
        let mut explicit = !c.writers.is_empty();
        for w in &c.writers {
            match family_of(w) {
                Some(f) => {
                    families.insert(f);
                }
                None => {
                    return Err(format!(
                        "refused: unknown writer family in Writer trailer on {}: {w}",
                        short(&c.sha)
                    ));
                }
            }
        }
        let mut fallback = c.fallback.clone();
        for h in &c.hand_edits {
            if let Some(f) = family_of(h) {
                explicit = true;
                families.insert(f);
            } else if !is_non_family_hand_edit(h) && h != "none" {
                fallback.push(h.clone());
            }
        }
        // A merge's author is only evidence when the range holds nothing but merges.
        if !(explicit || (c.merge && has_ordinary)) {
            let found: Vec<String> = fallback.iter().filter_map(|t| family_of(t)).collect();
            if found.is_empty() {
                families.extend(family_of(&c.author));
            } else {
                families.extend(found);
            }
        }
        per_commit.push((c.sha.clone(), families));
    }
    Ok(RangeFamilies { per_commit, models })
}

#[cfg(test)]
#[path = "writer_families_tests.rs"]
mod tests;

#[cfg(test)]
use crate::test_python;

#[cfg(test)]
#[test]
fn family_table_uses_the_checkout_without_inherited_python_settings() {
    let texts = BTreeSet::from(["gpt-6.2-sol".to_owned()]);
    let families = resolve_families(&texts, &test_python::command).unwrap();
    assert_eq!(families["gpt-6.2-sol"].as_deref(), Some("openai"));
}
