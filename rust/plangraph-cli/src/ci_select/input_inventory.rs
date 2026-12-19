//! Inventory the checkout files referenced by Rust test and policy code.
use regex::Regex;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// Walk repository Rust sources without descending into generated targets.
fn sources(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() && entry.file_name() != "target" {
            sources(&entry.path(), files);
        } else if kind.is_file() && entry.path().extension().is_some_and(|ext| ext == "rs") {
            files.push(entry.path());
        }
    }
}

/// Resolve Rust file reads, includes, and checkout-relative Python test selectors.
pub(super) fn repo_inputs(root: &Path) -> BTreeMap<String, String> {
    let include = Regex::new(r"include_(str|bytes)!\s*\(\s*$").unwrap();
    let join = Regex::new(r"\.join\(\s*$").unwrap();
    let root_read = Regex::new(r"\b(?:read|read_to_string|open)\(\s*$").unwrap();
    let manifest_ref = Regex::new(r#"env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)"#).unwrap();
    let tokens = Regex::new(concat!(
        r#"(?s)//[^\n]*|/\*.*?\*/|"#,
        r#"b?'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|[^\n])|[^'\\\n])'|"#,
        r#"r(#{0,16})"|"(?:\\.|[^"\\])*""#,
    ))
    .unwrap();
    let mut files = Vec::new();
    sources(&root.join("rust"), &mut files);
    files.sort();
    let mut inputs = BTreeMap::new();
    for source in files {
        let directory = source.parent().unwrap();
        let manifest = directory
            .ancestors()
            .find(|dir| dir.join("Cargo.toml").is_file())
            .unwrap();
        let text = fs::read_to_string(&source).unwrap();
        let uses_manifest = manifest_ref.is_match(&text);
        let mut pos = 0;
        while let Some(token) = tokens.captures_at(&text, pos) {
            let hit = token.get(0).unwrap();
            pos = hit.end();
            let mut value = if let Some(hashes) = token.get(1) {
                let closing = format!("\"{}", hashes.as_str());
                let Some(end) = text[pos..].find(&closing) else {
                    continue;
                };
                let value = &text[pos..pos + end];
                pos += end + closing.len();
                value
            } else if hit.as_str().starts_with('"') {
                &hit.as_str()[1..hit.as_str().len() - 1]
            } else {
                continue;
            };
            let before = &text[..hit.start()];
            // Inspect the last 40 characters rather than every prefix of the source.
            let context_start = before
                .char_indices()
                .rev()
                .nth(39)
                .map_or(0, |(offset, _)| offset);
            let context = &before[context_start..];
            if value.contains('\n') && !context.contains("include_") {
                continue;
            }
            let mut bases = Vec::new();
            if include.is_match(context) || (context.trim().is_empty() && include.is_match(before))
            {
                bases.push(directory);
            }
            let selects_python_test = value.starts_with("tests/")
                && value.ends_with(".py")
                && context.trim_end().ends_with("==");
            if root_read.is_match(context) || selects_python_test {
                bases.push(root);
            }
            if uses_manifest {
                if let Some(relative) = value.strip_prefix("{}/") {
                    value = relative;
                    bases.push(manifest);
                }
                if join.is_match(context) || (context.trim().is_empty() && join.is_match(before)) {
                    bases.push(root);
                }
            }
            if value.contains("../") {
                bases.extend([directory, manifest]);
                if uses_manifest && value.starts_with("/../") {
                    value = value.trim_start_matches('/');
                }
            }
            for base in bases {
                let Ok(path) = base.join(value).canonicalize() else {
                    continue;
                };
                let Ok(relative) = path.strip_prefix(root) else {
                    continue;
                };
                if path.is_file()
                    && !relative.starts_with("rust")
                    && !relative.components().any(|p| p.as_os_str() == ".git")
                {
                    let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
                    inputs.insert(
                        relative.to_string_lossy().replace('\\', "/"),
                        format!("{}:{line}", source.strip_prefix(root).unwrap().display()),
                    );
                }
            }
        }
    }
    inputs
}
