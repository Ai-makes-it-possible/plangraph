//! Read the pytest fixtures a module declares and the arguments a function requests.
use super::module::{keyword, Module};
use super::values::norm;
use std::collections::HashMap;
use tree_sitter::Node;

#[derive(Clone)]
pub(super) struct Fixture {
    pub params: Option<String>,
    pub autouse: bool,
    pub requests: Vec<String>,
}

/// The values a parametrized fixture gives every test that uses it.
pub(super) fn parameters(module: &Module<'_>, function: Node<'_>) -> Vec<String> {
    let Some(list) = function.child_by_field_name("parameters") else {
        return Vec::new();
    };
    let mut cursor = list.walk();
    list.named_children(&mut cursor)
        .filter_map(|node| {
            let name = node
                .child_by_field_name("name")
                .or_else(|| (node.kind() == "typed_parameter").then(|| node.named_child(0))?)
                .unwrap_or(node);
            (name.kind() == "identifier").then(|| module.text(name).to_owned())
        })
        .filter(|name| name != "self" && name != "cls")
        .collect()
}

/// The fixtures the functions of one module declare.
pub(super) fn declared(module: &Module<'_>, node: Node<'_>, found: &mut HashMap<String, Fixture>) {
    if node.kind() == "decorated_definition" {
        let function = node.child_by_field_name("definition");
        let mut cursor = node.walk();
        for decorator in node
            .named_children(&mut cursor)
            .filter(|child| child.kind() == "decorator")
        {
            let Some(expression) = decorator.named_child(0) else {
                continue;
            };
            let call = (expression.kind() == "call").then_some(expression);
            let callee = call
                .and_then(|call| call.child_by_field_name("function"))
                .unwrap_or(expression);
            if module.text(callee).rsplit('.').next() != Some("fixture") {
                continue;
            }
            let Some((function, name)) = function
                .and_then(|function| Some((function, function.child_by_field_name("name")?)))
            else {
                continue;
            };
            let named = call
                .and_then(|call| keyword(module, call, "name"))
                .map(|value| module.text(value).trim_matches(['"', '\'']));
            found.insert(
                named.unwrap_or(module.text(name)).to_owned(),
                Fixture {
                    params: call
                        .and_then(|call| keyword(module, call, "params"))
                        .map(|value| norm(module, value)),
                    autouse: call
                        .and_then(|call| keyword(module, call, "autouse"))
                        .is_some_and(|value| module.text(value) == "True"),
                    requests: parameters(module, function),
                },
            );
        }
    }
    if node.kind() != "function_definition" {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            declared(module, child, found);
        }
    }
}
