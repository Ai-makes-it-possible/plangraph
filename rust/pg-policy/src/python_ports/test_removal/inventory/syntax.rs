//! Read the syntax of one Python module: its literals, calls and decorators.

use super::Axis;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

pub(super) struct Source<'a> {
    pub text: &'a str,
    /// Module-level names bound once to a literal list or tuple and never touched again.
    pub literals: BTreeMap<String, Node<'a>>,
}

impl<'a> Source<'a> {
    pub fn of(&self, node: Node<'_>) -> &'a str {
        &self.text[node.byte_range()]
    }

    /// The node's tokens without layout, comments or trailing commas.
    pub fn normal(&self, node: Node<'_>) -> String {
        if node.kind() == "comment" {
            return String::new();
        }
        if node.kind() == "string" || node.child_count() == 0 {
            return self.of(node).to_owned();
        }
        let mut parts: Vec<String> = Vec::new();
        for child in children(node) {
            if matches!(child.kind(), ")" | "]" | "}") && parts.last().is_some_and(|p| p == ",") {
                parts.pop();
            }
            let part = self.normal(child);
            if !part.is_empty() {
                parts.push(part);
            }
        }
        parts.join(" ")
    }
}

pub(super) fn children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).collect()
}

pub(super) fn named(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| child.kind() != "comment")
        .collect()
}

/// Every node below and including this one.
pub(super) fn descendants(node: Node<'_>) -> Vec<Node<'_>> {
    let mut all = vec![node];
    let mut at = 0;
    while at < all.len() {
        let next = children(all[at]);
        all.extend(next);
        at += 1;
    }
    all
}

/// The decorator expressions and the definition they apply to.
pub(super) fn definition(node: Node<'_>) -> (Vec<Node<'_>>, Node<'_>) {
    if node.kind() != "decorated_definition" {
        return (Vec::new(), node);
    }
    let decorators = named(node)
        .into_iter()
        .filter(|child| child.kind() == "decorator")
        .filter_map(|child| named(child).first().copied())
        .collect();
    let inner = node.child_by_field_name("definition").unwrap_or(node);
    (decorators, inner)
}

/// The arguments of a call to a function or method with this name.
pub(super) fn call<'a>(source: &Source<'_>, node: Node<'a>, name: &str) -> Option<Vec<Node<'a>>> {
    if node.kind() != "call" {
        return None;
    }
    let function = source.of(node.child_by_field_name("function")?);
    (function.rsplit('.').next() == Some(name)).then(|| {
        node.child_by_field_name("arguments")
            .map(named)
            .unwrap_or_default()
    })
}

pub(super) fn keyword<'a>(source: &Source<'_>, args: &[Node<'a>], name: &str) -> Option<Node<'a>> {
    args.iter()
        .filter(|arg| arg.kind() == "keyword_argument")
        .find(|arg| {
            arg.child_by_field_name("name")
                .is_some_and(|n| source.of(n) == name)
        })
        .and_then(|arg| arg.child_by_field_name("value"))
}

/// A literal list or tuple, directly or through an untouched module constant.
pub(super) fn literal<'a>(source: &Source<'a>, node: Node<'a>) -> Option<Vec<Node<'a>>> {
    let node = match node.kind() {
        "identifier" => *source.literals.get(source.of(node))?,
        _ => node,
    };
    if !matches!(node.kind(), "list" | "tuple") {
        return None;
    }
    let items = named(node);
    (!items.iter().any(|item| item.kind() == "list_splat")).then_some(items)
}

/// Read one `parametrize` call; `None` when its rows cannot be listed.
pub(super) fn axis(source: &Source<'_>, args: &[Node<'_>]) -> Option<Axis> {
    let positional: Vec<_> = args
        .iter()
        .filter(|arg| arg.kind() != "keyword_argument")
        .copied()
        .collect();
    let names = keyword(source, args, "argnames").or(positional.first().copied())?;
    let values = keyword(source, args, "argvalues").or(positional.get(1).copied())?;
    let unquote = |node: Node<'_>| {
        (node.kind() == "string").then(|| source.of(node).trim_matches(['"', '\'']).to_owned())
    };
    let names = match unquote(names) {
        Some(text) => text,
        None => literal(source, names)?
            .into_iter()
            .map(unquote)
            .collect::<Option<Vec<_>>>()?
            .join(","),
    };
    let names = names
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    let ids = keyword(source, args, "ids").and_then(|node| literal(source, node));
    let mut rows: Vec<(String, usize)> = Vec::new();
    for (index, value) in literal(source, values)?.into_iter().enumerate() {
        let mut row = source.normal(value);
        if let Some(id) = ids.as_ref().and_then(|ids| ids.get(index)) {
            row = format!("{row} id={}", source.normal(*id));
        }
        let nth = rows.iter().filter(|(other, _)| *other == row).count();
        rows.push((row, nth));
    }
    Some(Axis { names, rows })
}

/// Names bound once at module level to a literal and not mutated anywhere.
pub(super) fn literal_constants<'a>(text: &str, root: Node<'a>) -> BTreeMap<String, Node<'a>> {
    let mut bound: BTreeMap<String, Vec<Node<'a>>> = BTreeMap::new();
    for statement in named(root) {
        let Some(assignment) = named(statement)
            .first()
            .copied()
            .filter(|node| node.kind() == "assignment")
        else {
            continue;
        };
        if let (Some(left), Some(right)) = (
            assignment.child_by_field_name("left"),
            assignment.child_by_field_name("right"),
        ) {
            bound
                .entry(text[left.byte_range()].to_owned())
                .or_default()
                .push(right);
        }
    }
    let touched: BTreeSet<&str> = descendants(root)
        .into_iter()
        .filter_map(|node| match node.kind() {
            "augmented_assignment" => node.child_by_field_name("left"),
            "attribute" | "subscript" => node
                .child_by_field_name("object")
                .or_else(|| node.child_by_field_name("value")),
            _ => None,
        })
        .map(|node| &text[node.byte_range()])
        .collect();
    bound
        .into_iter()
        .filter(|(name, values)| values.len() == 1 && !touched.contains(name.as_str()))
        .map(|(name, values)| (name, values[0]))
        .collect()
}

/// Parameter names of a function definition.
pub(super) fn parameters(source: &Source<'_>, function: Node<'_>) -> Vec<String> {
    let Some(list) = function.child_by_field_name("parameters") else {
        return Vec::new();
    };
    named(list)
        .into_iter()
        .filter_map(|parameter| match parameter.kind() {
            "identifier" => Some(parameter),
            _ => parameter
                .child_by_field_name("name")
                .or_else(|| named(parameter).first().copied()),
        })
        .map(|node| source.of(node).to_owned())
        .collect()
}
