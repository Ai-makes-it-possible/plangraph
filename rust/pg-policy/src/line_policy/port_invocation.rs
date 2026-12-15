//! Parse the single Python handoff permitted for a declared Rust port.
use tree_sitter::Node;

/// Validate the call shape before inspecting the values forwarded in its argv list.
pub(super) fn validate(root: Node<'_>, line: &str, capability: &str) -> Option<()> {
    let text = |node: Node<'_>| &line[node.byte_range()];
    let literal = |node: Node<'_>, value: &str| {
        node.kind() == "string"
            && (text(node) == format!("\"{value}\"") || text(node) == format!("'{value}'"))
    };
    let statement = root.named_child(0)?;
    if root.has_error()
        || root.named_child_count() != 1
        || statement.end_byte() != line.len()
        || !matches!(
            statement.kind(),
            "expression_statement" | "return_statement"
        )
    {
        return None;
    }
    let call = statement.named_child(0)?;
    if statement.named_child_count() != 1
        || call.kind() != "call"
        || text(call.child_by_field_name("function")?) != "subprocess.run"
    {
        return None;
    }
    let args = call.child_by_field_name("arguments")?;
    let argv = args.named_child(0)?;
    if argv.kind() != "list"
        || !literal(argv.named_child(0)?, "plangraph")
        || !literal(argv.named_child(1)?, capability)
    {
        return None;
    }
    if args.named_child_count() != 1 {
        let check = args.named_child(1)?;
        if args.named_child_count() != 2
            || check.kind() != "keyword_argument"
            || text(check.child_by_field_name("name")?) != "check"
            || text(check.child_by_field_name("value")?) != "True"
        {
            return None;
        }
    }
    let mut cursor = argv.walk();
    let valid = argv.named_children(&mut cursor).skip(2).all(port_value);
    valid.then_some(())
}

/// Accept reads, literals and argument expansion while forbidding nested calls and assignments.
fn port_value(value: Node<'_>) -> bool {
    let mut pending = vec![value];
    while let Some(node) = pending.pop() {
        if !matches!(
            node.kind(),
            "identifier"
                | "attribute"
                | "subscript"
                | "slice"
                | "list_splat"
                | "list"
                | "tuple"
                | "parenthesized_expression"
                | "integer"
                | "unary_operator"
                | "string"
                | "string_start"
                | "string_content"
                | "string_end"
                | "escape_sequence"
                | "escape_interpolation"
                | "interpolation"
                | "type_conversion"
                | "format_specifier"
                | "format_expression"
        ) {
            return false;
        }
        pending.extend(node.named_children(&mut node.walk()));
    }
    true
}
