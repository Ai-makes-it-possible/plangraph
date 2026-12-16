//! Refuse new file-content decisions in the keeper's collection hook.
use pg_worker_core::retired::tracked;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use tree_sitter::{Node, Parser};

/// Index module-level functions, including definitions under conditional statements.
fn module_functions<'tree, 'src>(
    node: Node<'tree>,
    source: &'src str,
    functions: &mut BTreeMap<&'src str, Vec<Node<'tree>>>,
) {
    match node.kind() {
        "function_definition" => {
            if let Some(name) = node.child_by_field_name("name") {
                functions
                    .entry(&source[name.byte_range()])
                    .or_default()
                    .push(node);
            }
        }
        "class_definition" => {}
        _ => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                module_functions(child, source, functions);
            }
        }
    }
}

/// Collect direct calls in a hook or one of its helpers.
fn calls<'src>(node: Node<'_>, source: &'src str, names: &mut Vec<&'src str>) {
    if node.kind() == "call" {
        if let Some(function) = node.child_by_field_name("function") {
            names.push(&source[function.byte_range()]);
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        calls(child, source, names);
    }
}

/// Include the hook and its reachable helper definitions in the content-rule baseline.
fn content_rule<'src>(
    hook: Node<'_>,
    source: &'src str,
    functions: &BTreeMap<&str, Vec<Node<'_>>>,
) -> Option<Vec<&'src str>> {
    let mut pending = vec![hook];
    let mut visited = BTreeSet::new();
    let mut definitions = Vec::new();
    let mut reads_content = false;
    while let Some(function) = pending.pop() {
        if !visited.insert(function.start_byte()) {
            continue;
        }
        definitions.push(&source[function.byte_range()]);
        let mut names = Vec::new();
        calls(function, source, &mut names);
        for name in names {
            reads_content |= name == "open"
                || [".open", ".read_text", ".read_bytes"]
                    .iter()
                    .any(|suffix| name.ends_with(suffix));
            if let Some(helpers) = functions.get(name) {
                pending.extend(helpers);
            }
        }
    }
    reads_content.then(|| {
        definitions.sort_unstable();
        definitions
    })
}

/// Find whole-file reads reachable from each module-level collection hook.
fn content_hooks(source: &str) -> Result<Vec<Vec<&str>>, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .map_err(|error| error.to_string())?;
    let tree = parser
        .parse(source, None)
        .ok_or("cannot parse test collection hooks")?;
    let mut functions = BTreeMap::new();
    module_functions(tree.root_node(), source, &mut functions);
    Ok(functions
        .get("pytest_ignore_collect")
        .into_iter()
        .flatten()
        .filter_map(|hook| content_rule(*hook, source, &functions))
        .collect())
}

/// Compare whole-file content tests in the committed pytest collection hook.
pub(super) fn regressions(repo: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    const PATH: &str = "tests/conftest.py";
    let prior = tracked(repo, base, PATH)?.unwrap_or_default();
    let next = tracked(repo, head, PATH)?.unwrap_or_default();
    let old = content_hooks(&prior)?;
    if content_hooks(&next)?.iter().any(|hook| !old.contains(hook)) {
        return Ok(vec![format!("{PATH}: pytest_ignore_collect reads source to skip a whole file. Name individual tests and give each skip a reason (D-7209).")]);
    }
    Ok(vec![])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collection_check_finds_reads_in_conditional_hooks_and_helpers() {
        let direct =
            "if enabled:\n    def pytest_ignore_collect(path):\n        return path.read_text()\n";
        assert_eq!(content_hooks(direct).unwrap().len(), 1);

        let prefix = "def pytest_ignore_collect(path):\n    return helper(path)\ndef helper(path):\n    return inner(path)\n";
        let pure = format!("{prefix}def inner(path):\n    return path.name == 'fixture'\n");
        assert!(content_hooks(&pure).unwrap().is_empty());
        let broad = format!("{prefix}def inner(path):\n    return path.read_bytes()\n");
        assert_eq!(content_hooks(&broad).unwrap().len(), 1);

        let unrelated = "def pytest_ignore_collect(path):\n    return False\ndef other(path):\n    return path.read_text()\n";
        assert!(content_hooks(unrelated).unwrap().is_empty());
    }

    #[test]
    fn collection_check_detects_changes_to_an_existing_reading_helper() {
        let source = "def pytest_ignore_collect(path):\n    return helper(path)\ndef helper(path):\n    return path.read_text() == 'before'\n";
        let changed = source.replace("before", "after");
        assert_ne!(
            content_hooks(source).unwrap(),
            content_hooks(&changed).unwrap()
        );
    }
}
