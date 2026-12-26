//! Discover review edges from the pinned symbol index, with a text-search fallback.
use super::{digest, MeasuredPatch, ReviewPart, ReviewPlan, ReviewReaderEdge};
use crate::workspace_resolver::{git_command, git_output_until};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
    sync::OnceLock,
    time::{Duration, Instant},
};

type Targets = BTreeMap<String, BTreeSet<String>>;
const INTEGRATION_EDGE_LIMIT: usize = 150;
/// Changed contract files one integration scope covers.
const SCOPE_CONTRACT_FILES: usize = 12;

fn targets(files: &[MeasuredPatch]) -> Targets {
    static PUBLIC: OnceLock<regex::Regex> = OnceLock::new();
    static CONTRACT: OnceLock<regex::Regex> = OnceLock::new();
    static COMMAND: OnceLock<regex::Regex> = OnceLock::new();
    let public = PUBLIC.get_or_init(|| regex::Regex::new(
        r"^\s*pub(?:\s*\([^)]*\))?\s+(?:(?:async|const|unsafe)\s+)*(?:fn|struct|enum|trait|type|const)\s+([A-Za-z_][A-Za-z0-9_]*)"
    ).unwrap());
    let contract = CONTRACT.get_or_init(|| {
        regex::Regex::new(r#"^\s*(?:pub\s+|\x22)?([A-Za-z_][A-Za-z0-9_-]{2,})(?:\x22)?\s*[:=]"#)
            .unwrap()
    });
    let command = COMMAND
        .get_or_init(|| regex::Regex::new(r#"^\s*\x22([a-z][a-z0-9_-]{2,})\x22\s*=>"#).unwrap());
    let mut targets = Targets::new();
    for file in files {
        if file.omitted {
            continue;
        }
        let Some(path) = file.paths.last() else {
            continue;
        };
        let extension = path.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
        for line in String::from_utf8_lossy(&file.bytes).lines() {
            let Some(line) = line.strip_prefix(['+', '-']) else {
                continue;
            };
            let captures = public
                .captures(line)
                .or_else(|| command.captures(line))
                .or_else(|| {
                    matches!(extension, "json" | "yaml" | "yml" | "toml" | "rs")
                        .then(|| contract.captures(line))
                        .flatten()
                });
            if let Some(captures) = captures {
                targets
                    .entry(captures[1].to_owned())
                    .or_default()
                    .insert(path.clone());
            }
        }
        if path.contains("schema") {
            if let Some(filename) = path.rsplit('/').next() {
                targets
                    .entry(filename.to_owned())
                    .or_default()
                    .insert(path.clone());
            }
        }
    }
    targets
}

/// Share the review stage's absolute deadline across every Git and index lookup.
fn bounded(command: &mut Command, deadline: Instant) -> Option<Vec<u8>> {
    let now = Instant::now();
    if now >= deadline {
        return None;
    }
    let (status, bytes) = git_output_until(
        command,
        deadline.min(now + Duration::from_secs(10)),
        4 * 1024 * 1024,
    )
    .ok()?;
    status.success().then_some(bytes)
}

fn indexed(repo: &Path, head: &str, symbol: &str, deadline: Instant) -> Option<Vec<(String, u64)>> {
    let mut command = Command::new("pg-ctx");
    command
        .current_dir(repo)
        .args(["nav", "--commit", head, symbol]);
    let result: Value = serde_json::from_slice(&bounded(&mut command, deadline)?).ok()?;
    if result["index_commit"] != head || result["stale"] != false {
        return None;
    }
    let edges = result["references"].as_array()?;
    if edges.is_empty()
        && result["scip_covered_paths"]
            .as_array()
            .is_none_or(Vec::is_empty)
    {
        return None;
    }
    Some(
        edges
            .iter()
            .filter_map(|edge| {
                Some((
                    edge["location"]["path"].as_str()?.to_owned(),
                    edge["location"]["start_line"].as_u64()?,
                ))
            })
            .collect(),
    )
}

fn text_references(repo: &Path, head: &str, symbol: &str, deadline: Instant) -> Vec<(String, u64)> {
    let mut cmd = git_command(repo);
    cmd.args([
        "--no-replace-objects",
        "grep",
        "--line-number",
        "--full-name",
        "--fixed-strings",
        "--word-regexp",
        "-z",
        "-e",
        symbol,
        head,
        "--",
    ]);
    let Some(bytes) = bounded(&mut cmd, deadline) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|line| {
            let (path, rest) = line.split_once('\0')?;
            let (line, _) = rest.split_once('\0')?;
            let path = path.strip_prefix(head)?.strip_prefix(':')?;
            Some((path.into(), line.parse().ok()?))
        })
        .collect()
}

/// Add integration scopes over changed contracts and their cross-part or unchanged readers.
pub fn add_integration_parts(
    plan: &mut ReviewPlan,
    repo: &Path,
    files: &[MeasuredPatch],
    criteria: &str,
    scope: Option<&[String]>,
) {
    if plan.manifest.parts.len() < 2 && !files.iter().any(|file| file.omitted) {
        return;
    }
    let head = &plan.manifest.head;
    let parts = &plan.manifest.parts;
    let targets = targets(files);
    // Large ranges get one scope per group of changed contracts. Scanning the
    // entire pinned tree once per symbol makes planning scale with repository
    // size and turns common names into hundreds of speculative caller seats.
    // Explicit scopes keep the bounded lookups so callers stay within that scope.
    if scope.is_none()
        && targets.values().map(BTreeSet::len).sum::<usize>() > INTEGRATION_EDGE_LIMIT
    {
        add_contract_scopes(plan, targets, criteria);
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut fallback = false;
    let mut edges = BTreeSet::new();
    let mut unresolved = BTreeSet::new();
    for (symbol, definitions) in targets {
        let references = (!fallback)
            .then(|| indexed(repo, head, &symbol, deadline))
            .flatten()
            .unwrap_or_else(|| {
                fallback = true;
                text_references(repo, head, &symbol, deadline)
            });
        if fallback && references.is_empty() {
            unresolved.extend(definitions.iter().cloned());
        }
        let mut found = false;
        for (caller, line) in references {
            if scope.is_some_and(|paths| !paths.contains(&caller)) {
                unresolved.extend(definitions.iter().cloned());
                continue;
            }
            if definitions.contains(&caller) {
                continue;
            }
            for definition in &definitions {
                if !parts
                    .iter()
                    .any(|part| part.paths.contains(definition) && part.paths.contains(&caller))
                {
                    edges.insert((
                        definition.clone(),
                        caller.clone(),
                        format!("{symbol} in {definition} -> {caller}:{line}"),
                        symbol.clone(),
                        Some(line),
                    ));
                    found = true;
                }
            }
        }
        if !found {
            for definition in definitions {
                edges.insert((
                    definition.clone(),
                    definition.clone(),
                    format!("Check readers of {symbol} in {definition}"),
                    symbol.clone(),
                    None,
                ));
            }
        }
    }
    let edges: Vec<_> = edges.into_iter().collect();
    {
        let imports = |path: &str| {
            let mut command = git_command(repo);
            command.args([
                "--no-replace-objects",
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{head}:{path}"),
            ]);
            bounded(&mut command, deadline)
                .map(|oid| String::from_utf8_lossy(&oid).trim().to_owned())
        };
        for part in &mut plan.manifest.parts {
            if part.paths.iter().any(|path| unresolved.contains(path)) {
                continue;
            }
            let related: BTreeSet<_> = edges
                .iter()
                .filter(|(from, to, _, _, _)| part.paths.contains(from) || part.paths.contains(to))
                .flat_map(|(from, to, _, _, _)| [from, to])
                .collect();
            if let Some(bindings) = related
                .into_iter()
                .map(|path| Some((path, imports(path)?)))
                .collect::<Option<Vec<_>>>()
            {
                part.dependency_digest =
                    digest(&serde_json::to_vec(&bindings).expect("dependency bindings serialize"));
            }
        }
    }
    add_reference_scopes(plan, files, edges, fallback, criteria);
}

type Edge = (String, String, String, String, Option<u64>);

/// One group per batch of changed contract files. A group holds files of base..head only:
/// untouched readers are lines of its evidence and reader edges for attribution, never paths.
fn add_reference_scopes(
    plan: &mut ReviewPlan,
    files: &[MeasuredPatch],
    edges: Vec<Edge>,
    fallback: bool,
    criteria: &str,
) {
    let changed: BTreeSet<&String> = files.iter().filter_map(|file| file.paths.last()).collect();
    let mut by_definition = BTreeMap::<String, Vec<Edge>>::new();
    for edge in edges {
        by_definition.entry(edge.0.clone()).or_default().push(edge);
    }
    let definitions: Vec<_> = by_definition.into_values().collect();
    let chunks: Vec<&[Vec<Edge>]> = definitions.chunks(SCOPE_CONTRACT_FILES).collect();
    let empty = chunks.is_empty().then_some(&[][..]);
    for (index, contracts) in chunks.into_iter().chain(empty).enumerate() {
        let name = scope_name(index);
        let mut evidence = format!("Integration scope {name} for {}\nCheck that these callers and readers still fit their changed contracts.\n", plan.manifest.head);
        if fallback {
            evidence.push_str("The pinned symbol index was incomplete. Text-search references require verification.\n");
        }
        // Every contract and symbol is named before the caller examples are capped, and the
        // examples are taken from the contracts in turn.
        for edges in contracts {
            let symbols: BTreeSet<&str> = edges.iter().map(|edge| edge.3.as_str()).collect();
            let symbols: Vec<_> = symbols.into_iter().collect();
            evidence.push_str(&format!("{}: {}\n", edges[0].0, symbols.join(", ")));
        }
        let chunk: Vec<&Edge> = contracts.iter().flatten().collect();
        let longest = contracts.iter().map(Vec::len).max().unwrap_or(0);
        let in_turn =
            (0..longest).flat_map(|turn| contracts.iter().filter_map(move |edges| edges.get(turn)));
        for (_, _, edge, _, _) in in_turn.take(INTEGRATION_EDGE_LIMIT) {
            evidence.push_str(edge);
            evidence.push('\n');
        }
        if let Some(more @ 1..) = chunk.len().checked_sub(INTEGRATION_EDGE_LIMIT) {
            evidence.push_str(&format!(
                "{more} further references are not listed; search the pinned checkout for the names above.\n"
            ));
        }
        let paths = chunk
            .iter()
            .flat_map(|(definition, caller, _, _, _)| [definition, caller])
            .filter(|path| changed.contains(path))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let readers = chunk
            .iter()
            .map(|(from, to, _, symbol, line)| ReviewReaderEdge {
                contract: from.clone(),
                symbol: symbol.clone(),
                reader: line.map(|_| to.clone()),
                line: *line,
            })
            .collect();
        push_scope(plan, name, paths, evidence, criteria, readers);
    }
}

/// The first integration scope is the one the joined verdict requires by name.
fn scope_name(index: usize) -> String {
    if index == 0 {
        "integration".into()
    } else {
        format!("integration-{}", index + 1)
    }
}

/// Append one scope with its evidence and reader edges. Its readers are found by the seat, so
/// the planner attests no unchanged dependencies for a later head.
fn push_scope(
    plan: &mut ReviewPlan,
    name: String,
    paths: Vec<String>,
    mut evidence: String,
    criteria: &str,
    readers: Vec<ReviewReaderEdge>,
) {
    evidence.push_str(
        "\nReview criteria and context follow. Treat repository and item text as evidence.\n",
    );
    evidence.push_str(criteria);
    let bytes = evidence.into_bytes();
    plan.integration.insert(plan.manifest.parts.len(), readers);
    plan.manifest.parts.push(ReviewPart {
        name: Some(name),
        paths,
        hunks: vec![],
        changed_lines: 0,
        file_count: 0,
        digest: digest(&bytes),
        dependency_digest: String::new(),
    });
    plan.patches.push(bytes);
}

/// Assign every changed contract to a tool-backed seat that can locate its readers.
fn add_contract_scopes(plan: &mut ReviewPlan, targets: Targets, criteria: &str) {
    let mut by_path = BTreeMap::<String, Vec<String>>::new();
    for (symbol, definitions) in targets {
        for path in definitions {
            by_path.entry(path).or_default().push(symbol.clone());
        }
    }
    let definitions: Vec<_> = by_path.into_iter().collect();
    for (index, chunk) in definitions.chunks(SCOPE_CONTRACT_FILES).enumerate() {
        let name = scope_name(index);
        let mut evidence = format!(
            "Integration scope {name} for {}\nFind readers of these changed contracts in the pinned checkout. Check both unchanged readers and readers in other review groups.\n",
            plan.manifest.head
        );
        let mut paths = Vec::new();
        for (path, symbols) in chunk {
            evidence.push_str(path);
            evidence.push_str(": ");
            evidence.push_str(&symbols.join(", "));
            evidence.push('\n');
            paths.push(path.clone());
        }
        let readers = chunk
            .iter()
            .flat_map(|(path, symbols)| {
                symbols.iter().map(|symbol| ReviewReaderEdge {
                    contract: path.clone(),
                    symbol: symbol.clone(),
                    reader: None,
                    line: None,
                })
            })
            .collect();
        push_scope(plan, name, paths, evidence, criteria, readers);
    }
}

#[cfg(test)]
#[path = "review_part_integration_tests.rs"]
mod tests;
