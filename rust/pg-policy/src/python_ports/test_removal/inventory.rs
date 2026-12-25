//! List the pytest cases a Python source declares, without executing it.

use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::{Node, Parser};

mod syntax;
use syntax::{
    axis, call, definition, descendants, keyword, literal_constants, named, parameters, Source,
};

/// Refuse to expand a product larger than any reviewable table.
const CASE_LIMIT: usize = 10_000;

/// One `parametrize` decorator: its argument names and each row with its occurrence number.
#[derive(Clone, PartialEq)]
pub(super) struct Axis {
    names: String,
    rows: Vec<(String, usize)>,
}

/// The cases of a test, or the source fingerprint of a test whose cases cannot be listed.
pub(super) enum Cases {
    Static(Vec<Axis>),
    Opaque(String),
}

/// One collected case: its table key and the rows that bind it.
pub(super) struct Case {
    pub key: String,
    binding: Vec<(String, String, usize, usize)>,
}

impl Case {
    /// The argument values bound by this case, to tell two cases with one key apart.
    pub fn identity(&self) -> String {
        format!("{:?}", self.binding)
    }
}

/// Parametrization a `conftest.py` imposes on the files below it.
#[derive(Default, Clone, PartialEq)]
pub(super) struct Inherited {
    fixtures: BTreeSet<String>,
    all: bool,
    pub source: String,
}

pub(super) struct Inventory {
    pub tests: BTreeMap<String, Cases>,
    pub provides: Inherited,
}

/// Expand a static test into its collected cases, indexed in decorator source order.
pub(super) fn cases(axes: &[Axis]) -> Result<Vec<Case>, String> {
    let mut cases = vec![Case {
        key: String::new(),
        binding: Vec::new(),
    }];
    for axis in axes {
        if cases.len().saturating_mul(axis.rows.len()) > CASE_LIMIT {
            return Err(format!("more than {CASE_LIMIT} cases"));
        }
        cases = cases
            .iter()
            .flat_map(|case| {
                axis.rows.iter().enumerate().map(|(index, (row, nth))| {
                    let mut binding = case.binding.clone();
                    binding.push((axis.names.clone(), row.clone(), *nth, axis.rows.len()));
                    let key = match case.key.as_str() {
                        "" => index.to_string(),
                        prefix => format!("{prefix}.{index}"),
                    };
                    Case { key, binding }
                })
            })
            .collect();
    }
    if axes.is_empty() {
        cases[0].key = "-".into();
    }
    Ok(cases)
}

/// Whether another version of the test still collects this case.
pub(super) fn holds(test: Option<&Cases>, case: &Case) -> bool {
    match test {
        None => false,
        Some(Cases::Opaque(_)) => case.binding.is_empty(),
        Some(Cases::Static(axes)) => case.binding.iter().all(|(names, row, nth, len)| {
            match axes.iter().find(|axis| &axis.names == names) {
                Some(axis) => axis.rows.iter().any(|(r, n)| r == row && n == nth),
                None => *len == 1,
            }
        }),
    }
}

/// Fixtures and hooks that multiply the cases of tests in scope.
fn providers(source: &Source<'_>, root: Node<'_>, inherited: &Inherited) -> Inherited {
    let mut found = inherited.clone();
    let mut own = Vec::new();
    let mut fixtures: Vec<(String, Vec<String>)> = Vec::new();
    for node in descendants(root) {
        let (decorators, function) = definition(node);
        if function.kind() != "function_definition" {
            continue;
        }
        let Some(name) = function.child_by_field_name("name") else {
            continue;
        };
        if source.of(name) == "pytest_generate_tests" {
            found.all = true;
            own.push(source.normal(node));
        }
        for decorator in decorators {
            let args = call(source, decorator, "fixture");
            if args.is_none() && !source.of(decorator).ends_with("fixture") {
                continue;
            }
            let args = args.unwrap_or_default();
            let public = keyword(source, &args, "name")
                .map(|node| source.of(node).trim_matches(['"', '\'']).to_owned())
                .unwrap_or_else(|| source.of(name).to_owned());
            if keyword(source, &args, "params").is_some() {
                found.fixtures.insert(public.clone());
                found.all |= keyword(source, &args, "autouse").is_some();
                own.push(source.normal(node));
            }
            fixtures.push((public, parameters(source, function)));
        }
    }
    loop {
        let before = found.fixtures.len();
        for (name, uses) in &fixtures {
            if uses.iter().any(|used| found.fixtures.contains(used)) {
                found.fixtures.insert(name.clone());
            }
        }
        if found.fixtures.len() == before {
            break;
        }
    }
    found.source = own.join("\n");
    found
}

struct Walk<'a> {
    source: Source<'a>,
    scope: Inherited,
    /// Statements other than tests, against which an unlisted case set is compared.
    context: String,
    tests: BTreeMap<String, Cases>,
}

impl<'a> Walk<'a> {
    fn test(&mut self, name: String, decorators: &[Node<'a>], function: Node<'a>) {
        let mut axes = Vec::new();
        let mut opaque = self.scope.all;
        let mut used = parameters(&self.source, function);
        for decorator in decorators {
            let text = self.source.of(*decorator);
            if let Some(args) = call(&self.source, *decorator, "parametrize") {
                match axis(&self.source, &args) {
                    Some(axis) => axes.push(axis),
                    None => opaque = true,
                }
            } else if let Some(args) = call(&self.source, *decorator, "usefixtures") {
                used.extend(
                    args.iter()
                        .map(|a| self.source.of(*a).trim_matches(['"', '\'']).to_owned()),
                );
            } else {
                opaque |= text.contains("parametrize") || self.alias(text);
            }
        }
        let direct: BTreeSet<&str> = axes.iter().flat_map(|axis| axis.names.split(',')).collect();
        opaque |= used
            .iter()
            .any(|name| self.scope.fixtures.contains(name) && !direct.contains(name.as_str()));
        let cases = if opaque {
            let decorators: Vec<_> = decorators.iter().map(|d| self.source.normal(*d)).collect();
            Cases::Opaque(format!(
                "{}\n{}\n{}",
                decorators.join("\n"),
                self.context,
                self.scope.source
            ))
        } else {
            Cases::Static(axes)
        };
        self.tests.insert(name, cases);
    }

    /// Whether a decorator is a module name bound to a parametrize mark.
    fn alias(&self, decorator: &str) -> bool {
        let base = decorator.split(['(', '.']).next().unwrap_or_default();
        self.context.lines().any(|line| {
            line.split_once('=')
                .is_some_and(|(left, right)| left.trim() == base && right.contains("parametrize"))
        })
    }

    fn block(&mut self, block: Node<'a>, prefix: &str, outer: &[Node<'a>]) {
        for statement in named(block) {
            let (decorators, inner) = definition(statement);
            let name = inner
                .child_by_field_name("name")
                .map(|n| self.source.of(n).to_owned());
            let all: Vec<Node<'a>> = outer.iter().chain(&decorators).copied().collect();
            match (inner.kind(), name, inner.child_by_field_name("body")) {
                ("function_definition", Some(name), _) if name.starts_with("test_") => {
                    self.test(format!("{prefix}{name}"), &all, inner);
                }
                ("class_definition", Some(name), Some(body)) => {
                    let mut all = all;
                    all.extend(marks(&self.source, body));
                    self.block(body, &format!("{prefix}{name}."), &all);
                }
                ("function_definition", ..) => {}
                _ => {
                    let nested: Vec<_> = descendants(statement)
                        .into_iter()
                        .filter(|node| {
                            matches!(node.kind(), "function_definition" | "class_definition")
                        })
                        .collect();
                    if !nested.is_empty() {
                        for child in named(statement) {
                            self.block(child, prefix, outer);
                        }
                    }
                }
            }
        }
    }
}

/// The `parametrize` marks assigned to `pytestmark` in this block.
fn marks<'a>(source: &Source<'_>, block: Node<'a>) -> Vec<Node<'a>> {
    named(block)
        .into_iter()
        .filter_map(|statement| named(statement).first().copied())
        .filter(|node| {
            node.kind() == "assignment"
                && node
                    .child_by_field_name("left")
                    .is_some_and(|left| source.of(left) == "pytestmark")
        })
        .filter_map(|node| node.child_by_field_name("right"))
        .flat_map(|right| match right.kind() {
            "list" | "tuple" => named(right),
            _ => vec![right],
        })
        .collect()
}

/// Parse a test source; an unreadable file is a refusal, never an empty inventory.
pub(super) fn parse(text: &str, inherited: &Inherited) -> Result<Inventory, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .map_err(|error| error.to_string())?;
    let tree = parser.parse(text, None).ok_or("Python parser stopped")?;
    let root = tree.root_node();
    if root.has_error() {
        return Err("Python source does not parse".into());
    }
    let source = Source {
        text,
        literals: literal_constants(text, root),
    };
    let scope = providers(&source, root, inherited);
    let context = named(root)
        .into_iter()
        .filter(|node| {
            let (_, inner) = definition(*node);
            !matches!(
                inner.kind(),
                "function_definition"
                    | "class_definition"
                    | "import_statement"
                    | "import_from_statement"
            )
        })
        .map(|node| source.normal(node))
        .collect::<Vec<_>>()
        .join("\n");
    let outer = marks(&source, root);
    let provides = scope.clone();
    let mut walk = Walk {
        source,
        scope,
        context,
        tests: BTreeMap::new(),
    };
    walk.block(root, "", &outer);
    Ok(Inventory {
        tests: walk.tests,
        provides,
    })
}
