//! Find Python callers of a module in a pinned Git tree.
use super::blob;
use pg_worker_core::git::{git_bytes, GitError};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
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

#[derive(Default)]
struct ImportAliases<'a> {
    modules: BTreeMap<&'a str, &'a str>,
    functions: BTreeMap<&'a str, &'a str>,
}

impl<'a> ImportAliases<'a> {
    /// Collect names introduced by imports of the two standard dynamic import functions.
    fn record(&mut self, node: Node<'_>, source: &'a str) {
        let module = match node.kind() {
            "import_statement" => None,
            "import_from_statement" => node
                .child_by_field_name("module_name")
                .map(|name| &source[name.byte_range()]),
            _ => return,
        };
        for name in node.children_by_field_name("name", &mut node.walk()) {
            let original = name.child_by_field_name("name").unwrap_or(name);
            let alias = name.child_by_field_name("alias").unwrap_or(original);
            let (original, alias) = (&source[original.byte_range()], &source[alias.byte_range()]);
            match (module, original) {
                (None, "importlib" | "builtins") => {
                    self.modules.insert(alias, original);
                }
                (Some("importlib"), "import_module") | (Some("builtins"), "__import__") => {
                    self.functions.insert(alias, original);
                }
                _ => {}
            }
        }
    }

    /// Match the builtin, a from-import, or a module attribute, including aliases.
    fn function(&self, function: Node<'_>, source: &'a str) -> Option<&'a str> {
        let text = |node: Node<'_>| &source[node.byte_range()];
        match function.kind() {
            "identifier" if text(function) == "__import__" => Some("__import__"),
            "identifier" => self.functions.get(text(function)).copied(),
            "attribute" => {
                let object = text(function.child_by_field_name("object")?);
                let attribute = text(function.child_by_field_name("attribute")?);
                let module = self.modules.get(object).copied().unwrap_or(object);
                matches!(
                    (module, attribute),
                    ("importlib", "import_module") | ("builtins", "__import__")
                )
                .then_some(attribute)
            }
            _ => None,
        }
    }
}

/// Read a string literal or a constant concatenation, ignoring expressions and bytes.
fn literal(node: Node<'_>, source: &str) -> Option<String> {
    match node.kind() {
        "string" => {
            let mut cursor = node.walk();
            let mut children = node.named_children(&mut cursor);
            let opening = children.next()?;
            let prefix = source[opening.byte_range()].trim_end_matches(['\'', '"']);
            if !matches!(prefix.to_ascii_lowercase().as_str(), "" | "r" | "u") {
                return None;
            }
            let content = children.next()?;
            match content.kind() {
                "string_content" => Some(source[content.byte_range()].to_owned()),
                "string_end" => Some(String::new()),
                _ => None,
            }
        }
        "concatenated_string" => node
            .named_children(&mut node.walk())
            .filter(|child| child.kind() != "comment")
            .map(|child| literal(child, source))
            .collect(),
        "parenthesized_expression" => literal(node.named_child(0)?, source),
        "binary_operator" if &source[node.child_by_field_name("operator")?.byte_range()] == "+" => {
            let mut value = literal(node.child_by_field_name("left")?, source)?;
            value.push_str(&literal(node.child_by_field_name("right")?, source)?);
            Some(value)
        }
        _ => None,
    }
}

/// Read a named parameter or its positional equivalent.
fn argument<'a>(args: Node<'a>, source: &str, name: &str, index: usize) -> Option<Node<'a>> {
    let mut cursor = args.walk();
    let children: Vec<_> = args.named_children(&mut cursor).collect();
    children
        .iter()
        .filter(|arg| arg.kind() == "keyword_argument")
        .find(|arg| {
            arg.child_by_field_name("name")
                .is_some_and(|key| &source[key.byte_range()] == name)
        })
        .and_then(|arg| arg.child_by_field_name("value"))
        .or_else(|| {
            children
                .into_iter()
                .filter(|arg| !matches!(arg.kind(), "keyword_argument" | "comment"))
                .nth(index)
        })
}

/// Resolve the called importer and its literal module name, including a relative package.
fn dynamic_module(
    node: Node<'_>,
    source: &str,
    package: &str,
    aliases: &ImportAliases<'_>,
) -> Option<String> {
    let function = aliases.function(node.child_by_field_name("function")?, source)?;
    let args = node.child_by_field_name("arguments")?;
    let name = literal(argument(args, source, "name", 0)?, source)?;
    if !name.starts_with('.') {
        return Some(name);
    }
    if function != "import_module" {
        return None;
    }
    let argument = argument(args, source, "package", 1)?;
    let base = if argument.kind() == "identifier" && &source[argument.byte_range()] == "__package__"
    {
        package.to_owned()
    } else {
        literal(argument, source)?
    };
    imported_module(&name, &base)
}

/// Identify imports of the module or of any of its descendants.
fn imports(
    node: Node<'_>,
    source: &str,
    package: &str,
    target: &str,
    aliases: &ImportAliases<'_>,
) -> bool {
    let text = |node: Node<'_>| &source[node.byte_range()];
    let matches = |name: &str| {
        name == target
            || name
                .strip_prefix(target)
                .is_some_and(|rest| rest.starts_with('.'))
    };
    let matches_local = |name: &str| {
        matches(name) || (!package.is_empty() && matches(&format!("{package}.{name}")))
    };
    if node.kind() == "call" {
        return dynamic_module(node, source, package, aliases)
            .is_some_and(|name| matches_local(&name));
    }
    let module = match node.kind() {
        "import_from_statement" => {
            let Some(module) = node
                .child_by_field_name("module_name")
                .and_then(|name| imported_module(text(name), package))
            else {
                return false;
            };
            if matches_local(&module) {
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
            Some(module) => matches_local(&format!("{module}.{name}")),
            None => matches_local(name),
        })
}

/// Use the committed tree to identify real static and literal dynamic import references.
pub(super) fn references(rev: &str, path: &str) -> Result<BTreeSet<String>, String> {
    let target = module_name(path);
    let name = target.rsplit('.').next().unwrap_or(&target);
    let result = git_bytes(
        Path::new("."),
        &[
            "grep",
            "-z",
            "-l",
            "-I",
            "-E",
            "-e",
            &regex::escape(name),
            "-e",
            "importlib",
            "-e",
            "__import__",
            "-e",
            r"from[[:space:]]*(\.|\\[[:space:]]*$)",
            rev,
            "--",
            "*.py",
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
        let mut aliases = ImportAliases::default();
        let mut imports_or_calls = Vec::new();
        while let Some(node) = pending.pop() {
            if matches!(
                node.kind(),
                "import_statement" | "import_from_statement" | "call"
            ) {
                aliases.record(node, &source);
                imports_or_calls.push(node);
            }
            pending.extend(node.named_children(&mut node.walk()));
        }
        if imports_or_calls
            .into_iter()
            .any(|node| imports(node, &source, package, &target, &aliases))
        {
            found.insert(candidate.to_owned());
        }
    }
    Ok(found)
}
