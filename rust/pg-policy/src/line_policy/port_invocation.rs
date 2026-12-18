//! Parse the single Python handoff permitted for a declared Rust port.
use regex::Regex;
use std::{collections::HashSet, sync::LazyLock};
use tree_sitter::Node;

const IDENTIFIER: &str = r"[A-Za-z_][A-Za-z_0-9]*";
const STRING: &str = r#"(?:"[^"\\]*"|'[^'\\]*')"#;

static READ: LazyLock<Regex> = LazyLock::new(|| {
    let get = format!(r"\.get\({STRING}\)");
    let object = format!(r"{IDENTIFIER}(?:\.{IDENTIFIER}|{get}|\.get\({IDENTIFIER}{get}\))*");
    let attribute = format!(r"getattr\({object},\s*{STRING},\s*{STRING}\)");
    let marker = format!(r"str\({IDENTIFIER}\._path\({IDENTIFIER}\)\.with_name\({STRING}\)\)");
    regex(&format!(
        r"^(?:{object}(?:\s+or\s+{STRING})?|{attribute}|{marker}|os\.fspath\({IDENTIFIER}\))$"
    ))
});

static INPUT: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^(?:{IDENTIFIER}|json\.dumps\({IDENTIFIER},\s*default=str\))$"
    ))
});
static ENCODING: LazyLock<Regex> = LazyLock::new(|| regex(&format!("^{STRING}$")));

static ENVELOPE: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^(?:(?:return\s+)?PORT|return\s+json\.loads\(PORT\.stdout\)|{IDENTIFIER}\[{STRING}\]\s*=\s*PORT\.stdout\.strip\(\)|if {IDENTIFIER} := {IDENTIFIER} or \(json\.loads\(PORT\.stdout\) if {IDENTIFIER} else None\):)$"
    ))
});
static ASYNC_ENVELOPE: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^if not {IDENTIFIER}\.get\({STRING}\) or getattr\(\(await asyncio\.gather\(PORT, return_exceptions=True\)\)\[0\], 'returncode', 1\) != 0: {IDENTIFIER}\.cancel\(\)$"
    ))
});

// Only this optional metadata field may drop a missing, failed or timed-out bridge.
const OPTIONAL_EFFORT_ENVELOPE: &str = concat!(
    "with __import__(\"contextlib\").suppress(KeyError, TypeError, ValueError, OSError, ",
    "__import__(\"subprocess\").SubprocessError): record[\"effort_decision\"] = PORT.stdout.strip()"
);

/// Compile the fixed grammar for the small set of value reads and transport wrappers.
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid Python bridge grammar")
}

/// Match a sole invocation, then check the transport around it.
pub(super) fn validate(root: Node<'_>, source: &str, line: &str, capability: &str) -> Option<()> {
    if root.has_error() || root.named_child_count() != 1 {
        return None;
    }
    let text = |node: Node<'_>| &source[node.byte_range()];
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if let Some(kind) = (node.kind() == "call")
            .then(|| invocation(node, &text, capability))
            .flatten()
        {
            let envelope = format!(
                "{}PORT{}",
                line.get(..node.start_byte())?,
                line.get(node.end_byte()..)?
            );
            return match kind {
                Bridge::Direct => {
                    ENVELOPE.is_match(&envelope)
                        || (capability == "review-effort-annotation"
                            && envelope == OPTIONAL_EFFORT_ENVELOPE)
                }
                Bridge::Checked => envelope == "return json.loads(PORT.stdout)",
                Bridge::Async => ASYNC_ENVELOPE.is_match(&envelope),
            }
            .then_some(());
        }
        pending.extend(node.named_children(&mut node.walk()));
    }
    None
}

enum Bridge {
    Direct,
    Checked,
    Async,
}

/// Validate the bridge executable, literal subcommand, forwarded values, and process options.
fn invocation<'a>(
    call: Node<'_>,
    text: &impl Fn(Node<'_>) -> &'a str,
    capability: &str,
) -> Option<Bridge> {
    let function = text(call.child_by_field_name("function")?);
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let mut parts = arguments.named_children(&mut cursor);
    let kind = match function {
        "subprocess.run" | "__import__('subprocess').run" | "__import__(\"subprocess\").run" => {
            Bridge::Direct
        }
        "run" => Bridge::Checked,
        "asyncio.to_thread" => {
            if !matches!(
                text(parts.next()?),
                "subprocess.run"
                    | "__import__('subprocess').run"
                    | "__import__(\"subprocess\").run"
            ) {
                return None;
            }
            Bridge::Async
        }
        _ => return None,
    };
    let argv = parts.next()?;
    let exe = argv.named_child(0)?;
    let verb = argv.named_child(1)?;
    let literal = |node: Node<'_>, value: &str| {
        node.kind() == "string"
            && (text(node) == format!("\"{value}\"") || text(node) == format!("'{value}'"))
    };
    let executable = match kind {
        Bridge::Checked => text(exe) == "plangraph_command()",
        _ => literal(exe, "plangraph"),
    };
    if argv.kind() != "list" || !executable || !literal(verb, capability) {
        return None;
    }
    let mut cursor = argv.walk();
    if !argv
        .named_children(&mut cursor)
        .skip(2)
        .all(|value| port_value(value) || READ.is_match(text(value)))
    {
        return None;
    }
    let mut seen = HashSet::new();
    for kwarg in parts {
        let name = text(kwarg.child_by_field_name("name")?);
        let value = kwarg.child_by_field_name("value")?;
        if kwarg.kind() != "keyword_argument"
            || !seen.insert(name)
            || !transport_option(name, text(value))
        {
            return None;
        }
    }
    Some(kind)
}

/// Accept the input and output options used by the bridge and refuse process-control options.
fn transport_option(name: &str, text: &str) -> bool {
    match name {
        "input" => INPUT.is_match(text),
        "encoding" => ENCODING.is_match(text),
        "check" | "capture_output" | "text" => text == "True",
        "timeout" => text.bytes().all(|byte| byte.is_ascii_digit()),
        _ => false,
    }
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
