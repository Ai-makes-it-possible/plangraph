//! Evaluate a literal case list: lists and tuples, `+`, names bound once, imported names and one
//! comprehension over such a list. Everything else is unreadable.
use super::module::{arguments, parse, Module};
use super::Load;
use tree_sitter::Node;

/// One row of a case list, with its explicit pytest id when it has one.
pub(super) struct Row {
    pub value: String,
    pub id: String,
}

/// The token text of an expression, so layout, comments and trailing commas do not matter.
pub(super) fn norm(module: &Module<'_>, node: Node<'_>) -> String {
    let mut tokens = Vec::new();
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        if node.kind() == "comment" {
            continue;
        }
        if node.kind() == "string" || node.child_count() == 0 {
            let trailing = node.kind() == ","
                && node
                    .next_sibling()
                    .is_none_or(|next| matches!(next.kind(), ")" | "]" | "}"));
            if !trailing {
                tokens.push(module.text(node));
            }
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.children(&mut cursor).collect();
        pending.extend(children.into_iter().rev());
    }
    tokens.join(" ")
}

/// The canonical text of one parametrize row.
fn row(module: &Module<'_>, node: Node<'_>) -> Row {
    let is_param = node.kind() == "call"
        && node
            .child_by_field_name("function")
            .is_some_and(|name| matches!(module.text(name), "pytest.param" | "param"));
    if !is_param {
        return Row {
            value: norm(module, node),
            id: String::new(),
        };
    }
    let mut values = Vec::new();
    let mut id = String::new();
    for argument in arguments(node) {
        if argument.kind() != "keyword_argument" {
            values.push(norm(module, argument));
        } else if argument
            .child_by_field_name("name")
            .is_some_and(|name| module.text(name) == "id")
        {
            id = argument
                .child_by_field_name("value")
                .map_or_else(String::new, |value| norm(module, value));
        }
    }
    Row {
        value: format!("( {} )", values.join(" , ")),
        id,
    }
}

/// The rows an expression stands for, in written order.
pub(super) fn rows(
    module: &Module<'_>,
    node: Node<'_>,
    load: &Load<'_>,
    depth: u8,
) -> Result<Vec<Row>, String> {
    let unreadable = || {
        Err(format!(
            "the case list `{}` is not literal data",
            module
                .text(node)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        ))
    };
    if depth > 6 {
        return unreadable();
    }
    let mut cursor = node.walk();
    let children: Vec<_> = node
        .named_children(&mut cursor)
        .filter(|child| child.kind() != "comment")
        .collect();
    match node.kind() {
        "list" | "tuple" => {
            let mut found = Vec::new();
            for child in children {
                if child.kind() == "list_splat" {
                    let Some(inner) = child.named_child(0) else {
                        return unreadable();
                    };
                    found.extend(rows(module, inner, load, depth + 1)?);
                } else {
                    found.push(row(module, child));
                }
            }
            Ok(found)
        }
        "parenthesized_expression" => match children.as_slice() {
            [inner] => rows(module, *inner, load, depth + 1),
            _ => unreadable(),
        },
        "binary_operator" => {
            let (Some(left), Some(right), Some(operator)) = (
                node.child_by_field_name("left"),
                node.child_by_field_name("right"),
                node.child_by_field_name("operator"),
            ) else {
                return unreadable();
            };
            if operator.kind() != "+" {
                return unreadable();
            }
            let mut found = rows(module, left, load, depth + 1)?;
            found.extend(rows(module, right, load, depth + 1)?);
            Ok(found)
        }
        "list_comprehension" => match children.as_slice() {
            [body, clause] if clause.kind() == "for_in_clause" => {
                let (Some(left), Some(right)) = (
                    clause.child_by_field_name("left"),
                    clause.child_by_field_name("right"),
                ) else {
                    return unreadable();
                };
                let body = format!("{} for {}", norm(module, *body), norm(module, left));
                Ok(rows(module, right, load, depth + 1)?
                    .into_iter()
                    .map(|item| Row {
                        value: format!("{body} in {}", item.value),
                        id: String::new(),
                    })
                    .collect())
            }
            _ => unreadable(),
        },
        "identifier" => {
            let name = module.text(node);
            if module.mutated.contains(name) {
                return unreadable();
            }
            if let Some([value]) = module.constants.get(name).map(Vec::as_slice) {
                return rows(module, *value, load, depth + 1);
            }
            let Some((from, original)) = module.imports.get(name) else {
                return unreadable();
            };
            let Some(source) = load(from) else {
                return unreadable();
            };
            let tree = parse(&source)?;
            let other = Module::new(&source, &tree);
            match other.constants.get(original).map(Vec::as_slice) {
                Some([value]) if !other.mutated.contains(original) => {
                    rows(&other, *value, load, depth + 1)
                }
                _ => unreadable(),
            }
        }
        _ => unreadable(),
    }
}
