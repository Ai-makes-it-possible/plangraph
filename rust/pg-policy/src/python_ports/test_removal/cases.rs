//! Extract Python test names and literal pytest bindings from immutable source.
use super::strings;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Case {
    pub index: String,
    pub binding: Vec<(String, String)>,
    pub ids: Vec<String>,
    pub occurrence: usize,
}

impl Case {
    /// Match a case by binding, explicit IDs and occurrence independently of its source position.
    pub fn same(&self, other: &Self) -> bool {
        self.binding == other.binding
            && self.ids == other.ids
            && self.occurrence == other.occurrence
    }
}

struct Row {
    values: Vec<String>,
    id: Option<String>,
}

/// Get the source fragment covered by one syntax node.
pub(super) fn text<'s>(node: Node<'_>, source: &'s str) -> &'s str {
    &source[node.byte_range()]
}

/// List named syntax children without comments or punctuation.
pub(super) fn children(node: Node<'_>) -> Vec<Node<'_>> {
    node.named_children(&mut node.walk())
        .filter(|n| n.kind() != "comment")
        .collect()
}

/// Canonicalize supported literal values so whitespace and string quote changes preserve cases.
fn literal(node: Node<'_>, source: &str) -> Result<String, String> {
    match node.kind() {
        "string" | "concatenated_string" => strings::value(node, source),
        "integer" | "float" => Ok(text(node, source).replace('_', "")),
        "true" | "false" | "none" => Ok(text(node, source).to_owned()),
        "unary_operator" => {
            let operand = node
                .child_by_field_name("argument")
                .ok_or("invalid unary literal")?;
            let operator = node
                .child_by_field_name("operator")
                .map(|op| text(op, source));
            if !matches!(operand.kind(), "integer" | "float")
                || !matches!(operator, Some("-" | "+"))
            {
                return Err("requires static numeric unary operand".into());
            }
            Ok(format!(
                "{}{}",
                operator.unwrap(),
                literal(operand, source)?
            ))
        }
        "list" | "tuple" | "set" | "dictionary" | "pair" | "parenthesized_expression" => {
            let items = children(node)
                .into_iter()
                .map(|child| literal(child, source))
                .collect::<Result<Vec<_>, _>>()?;
            if node.kind() == "parenthesized_expression" && items.len() == 1 {
                return Ok(items.into_iter().next().unwrap());
            }
            Ok(format!("{}({})", node.kind(), items.join(",")))
        }
        _ => Err(format!(
            "requires static pytest case values, found {}",
            node.kind()
        )),
    }
}

/// Read literal pytest.param calls and preserve the optional explicit ID.
fn row(node: Node<'_>, source: &str, columns: usize) -> Result<Row, String> {
    let mut id = None;
    let values = if node.kind() == "call"
        && node
            .child_by_field_name("function")
            .is_some_and(|f| text(f, source) == "pytest.param")
    {
        let args = node
            .child_by_field_name("arguments")
            .ok_or("pytest.param missing arguments")?;
        let mut values = Vec::new();
        for item in children(args) {
            if item.kind() != "keyword_argument" {
                values.push(item);
                continue;
            }
            let name = item
                .child_by_field_name("name")
                .ok_or("invalid pytest.param keyword")?;
            let value = item
                .child_by_field_name("value")
                .ok_or("invalid pytest.param keyword value")?;
            match text(name, source) {
                "id" if value.kind() == "none" => {}
                "id" => id = Some(strings::string(value, source)?),
                "marks" => {}
                _ => return Err("unsupported pytest.param keyword".into()),
            }
        }
        values
    } else if columns == 1 {
        vec![node]
    } else if matches!(node.kind(), "list" | "tuple") {
        children(node)
    } else {
        return Err("requires a static pytest tuple or list row".into());
    };
    if values.len() != columns {
        return Err("pytest row has the wrong number of values".into());
    }
    Ok(Row {
        values: values
            .into_iter()
            .map(|part| literal(part, source))
            .collect::<Result<_, _>>()?,
        id,
    })
}

/// Parse one literal parametrization axis and any explicit decorator IDs.
fn axis<'a>(
    call: Node<'a>,
    source: &str,
    constants: &BTreeMap<String, Node<'a>>,
) -> Result<(Vec<String>, Vec<Row>), String> {
    let args = call
        .child_by_field_name("arguments")
        .ok_or("parametrize missing arguments")?;
    let mut positional = Vec::new();
    let mut keywords = BTreeMap::new();
    for arg in children(args) {
        if arg.kind() == "keyword_argument" {
            let name = arg
                .child_by_field_name("name")
                .ok_or("parametrize missing keyword name")?;
            let value = arg
                .child_by_field_name("value")
                .ok_or("parametrize missing keyword value")?;
            keywords.insert(text(name, source), value);
        } else {
            positional.push(arg);
        }
    }
    if positional.len() > 2
        || keywords.keys().any(|key| {
            !matches!(
                *key,
                "argnames" | "argvalues" | "ids" | "indirect" | "scope"
            )
        })
        || keywords
            .get("indirect")
            .is_some_and(|n| n.kind() != "false")
    {
        return Err("requires static direct pytest parametrization".into());
    }
    let field = |index, name| match (positional.get(index).copied(), keywords.get(name).copied()) {
        (Some(node), None) | (None, Some(node)) => Ok(node),
        _ => Err("parametrize needs unique argnames and argvalues"),
    };
    let resolve = |mut node: Node<'a>| {
        for _ in 0..constants.len() {
            let Some(value) = constants
                .get(text(node, source))
                .filter(|_| node.kind() == "identifier")
            else {
                break;
            };
            node = *value;
        }
        node
    };
    let names = resolve(field(0, "argnames")?);
    let labels: Vec<String> = if matches!(names.kind(), "list" | "tuple") {
        children(names)
            .into_iter()
            .map(|name| strings::string(name, source))
            .collect::<Result<_, _>>()?
    } else {
        strings::string(names, source)?
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };
    if labels.is_empty() || labels.iter().collect::<BTreeSet<_>>().len() != labels.len() {
        return Err("invalid pytest argument names".into());
    }
    let values = resolve(field(1, "argvalues")?);
    if !matches!(values.kind(), "list" | "tuple") {
        return Err("requires a static pytest argument list or tuple".into());
    }
    let mut rows = children(values)
        .into_iter()
        .map(|part| row(part, source, labels.len()))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(ids) = keywords
        .get("ids")
        .copied()
        .map(resolve)
        .filter(|ids| ids.kind() != "none")
    {
        let ids_rows = children(ids);
        if !matches!(ids.kind(), "list" | "tuple") || ids_rows.len() != rows.len() {
            return Err("requires static pytest IDs matching the argument rows".into());
        }
        for (row, id) in rows.iter_mut().zip(ids_rows) {
            if row.id.is_none() && id.kind() != "none" {
                row.id = Some(strings::string(id, source)?);
            }
        }
    }
    Ok((labels, rows))
}

/// Build the cartesian product in source decorator order, bounded against oversized input.
pub(super) fn expand<'a>(
    decorators: &[Node<'a>],
    source: &str,
    constants: &BTreeMap<String, Node<'a>>,
) -> Result<Vec<Case>, String> {
    let mut cases = vec![Case {
        index: "-".into(),
        binding: vec![],
        ids: vec![],
        occurrence: 0,
    }];
    let mut bound_names = BTreeSet::new();
    for call in decorators {
        let (labels, rows) = axis(*call, source, constants)?;
        if labels.iter().any(|name| !bound_names.insert(name.clone())) {
            return Err("repeated pytest argument across decorators".into());
        }
        if cases.len().saturating_mul(rows.len()) > 10_000 {
            return Err("oversized pytest parameter inventory".into());
        }
        let mut combined = Vec::with_capacity(cases.len() * rows.len());
        for prior in &cases {
            for (position, row) in rows.iter().enumerate() {
                let mut next = prior.clone();
                next.index = if prior.index == "-" {
                    position.to_string()
                } else {
                    format!("{}.{position}", prior.index)
                };
                next.binding
                    .extend(labels.iter().cloned().zip(row.values.iter().cloned()));
                next.ids.extend(row.id.iter().cloned());
                combined.push(next);
            }
        }
        cases = combined;
    }
    let mut seen = BTreeMap::<_, usize>::new();
    for case in &mut cases {
        case.binding.sort();
        let n = seen.entry((&case.binding, &case.ids)).or_default();
        case.occurrence = *n;
        *n += 1;
    }
    Ok(cases)
}
