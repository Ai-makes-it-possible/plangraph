//! Find Python callers of a module in a pinned Git tree.
use super::blob;
use pg_worker_core::git::{git_bytes, GitError};
use std::{collections::BTreeSet, path::Path};
use tree_sitter::{Node, Parser};

/// Resolve the repository path to the Python module it defines.
fn module_name(path: &str) -> String {
    let path = path.strip_prefix("src/").unwrap_or(path);
    path.strip_suffix("/__init__.py")
        .unwrap_or_else(|| path.trim_end_matches(".py"))
        .replace('/', ".")
}

/// Resolve a relative import against the importing file's package.
fn imported_module(import: &str, package: &str) -> Option<String> {
    let path = import.trim_start_matches('.');
    let levels = import.len() - path.len();
    if levels == 0 {
        return Some(path.to_owned());
    }
    let mut package = package;
    for _ in 1..levels {
        (package, _) = package.rsplit_once('.')?;
    }
    if package.is_empty() {
        return None;
    }
    Some(if path.is_empty() {
        package.to_owned()
    } else {
        format!("{package}.{path}")
    })
}

/// Identify imports of the module or of any of its descendants.
fn imports(node: Node<'_>, source: &str, package: &str, target: &str) -> bool {
    let text = |node: Node<'_>| &source[node.byte_range()];
    let matches = |name: &str| {
        name == target
            || name
                .strip_prefix(target)
                .is_some_and(|rest| rest.starts_with('.'))
    };
    if node.kind() == "call" {
        let function = node.child_by_field_name("function").map(text);
        if matches!(function, Some("__import__" | "importlib.import_module")) {
            return node
                .child_by_field_name("arguments")
                .and_then(|args| args.named_child(0))
                .filter(|argument| argument.kind() == "string")
                .and_then(|argument| argument.named_child(1))
                .filter(|content| content.kind() == "string_content")
                .is_some_and(|content| matches(text(content)));
        }
    }
    let module = match node.kind() {
        "import_from_statement" => {
            let Some(module) = node
                .child_by_field_name("module_name")
                .and_then(|name| imported_module(text(name), package))
            else {
                return false;
            };
            if matches(&module) {
                return true;
            }
            Some(module)
        }
        "import_statement" => None,
        _ => return false,
    };
    node.children_by_field_name("name", &mut node.walk())
        .map(|name| name.child_by_field_name("name").unwrap_or(name))
        .map(text)
        .any(|name| match &module {
            Some(module) => matches(&format!("{module}.{name}")),
            None => matches(name) || (!package.is_empty() && matches(&format!("{package}.{name}"))),
        })
}

/// Use the committed tree to identify real static and literal dynamic import references.
pub(super) fn references(rev: &str, path: &str) -> Result<BTreeSet<String>, String> {
    let target = module_name(path);
    let name = target.rsplit('.').next().unwrap_or(&target);
    let result = git_bytes(
        Path::new("."),
        &[
            "grep", "-z", "-l", "-I", "-F", "-w", "-e", name, rev, "--", "*.py",
        ],
    );
    let candidates = match result {
        Ok(out) => String::from_utf8(out).map_err(|err| err.to_string())?,
        Err(GitError::Failed {
            code: Some(1),
            stderr,
            ..
        }) if stderr.is_empty() => String::new(),
        Err(err) => return Err(err.to_string()),
    };
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .map_err(|err| err.to_string())?;
    let mut found = BTreeSet::new();
    for candidate in candidates.split_terminator('\0') {
        let candidate = candidate
            .strip_prefix(&format!("{rev}:"))
            .ok_or("malformed Python reference path")?;
        if candidate == path {
            continue;
        }
        let name = module_name(candidate);
        let package = if candidate.ends_with("/__init__.py") {
            name.as_str()
        } else {
            name.rsplit_once('.').map_or("", |(package, _)| package)
        };
        let source = blob(rev, candidate)?;
        let tree = parser
            .parse(&source, None)
            .ok_or("Python reference parse failed")?;
        let mut pending = vec![tree.root_node()];
        while let Some(node) = pending.pop() {
            if imports(node, &source, package, &target) {
                found.insert(candidate.to_owned());
                break;
            }
            pending.extend(node.named_children(&mut node.walk()));
        }
    }
    Ok(found)
}
