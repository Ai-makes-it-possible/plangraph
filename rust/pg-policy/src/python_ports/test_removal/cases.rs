//! Read the pytest tests of one committed Python source and the cases each of them collects,
//! without running Python. A case list that cannot be read statically is reported with its
//! reason, never guessed.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

mod fixtures;
mod module;
mod values;
use fixtures::{declared, parameters, Fixture};
use module::{arguments, keyword, parse, Module};
use values::{norm, rows, Row};

const MAX_CASES: usize = 5000;

/// Source of another module of the same tree, by its dotted name.
pub(super) type Load<'a> = dyn Fn(&str) -> Option<String> + 'a;

/// One collected case: `label` is what a parity row names, `key` identifies the bound values.
#[derive(Debug, Clone)]
pub(super) struct Case {
    pub label: String,
    pub key: String,
}

pub(super) struct TestFunction {
    pub cases: Result<Vec<Case>, String>,
    /// Every input of the case list, to tell an untouched unreadable list from a changed one.
    pub fingerprint: String,
}

#[derive(Default)]
pub(super) struct Inventory {
    /// Tests by class-qualified name.
    pub tests: BTreeMap<String, TestFunction>,
    /// Parameter lists of the parametrized fixtures this file defines.
    pub fixtures: BTreeMap<String, String>,
}

/// One `parametrize` decorator: the names it binds and its rows in their written order.
struct Dim {
    names: String,
    rows: Result<Vec<Row>, String>,
}

/// The `parametrize` calls an expression stands for, following names bound to a decorator.
fn dims(module: &Module<'_>, expression: Node<'_>, load: &Load<'_>, depth: u8) -> Vec<Dim> {
    let unreadable = |why: &str| {
        vec![Dim {
            names: norm(module, expression),
            rows: Err(why.to_owned()),
        }]
    };
    let callee = if expression.kind() == "call" {
        expression.child_by_field_name("function")
    } else {
        Some(expression)
    };
    let Some(callee) = callee else {
        return Vec::new();
    };
    let name = module.text(callee);
    if name.rsplit('.').next() == Some("parametrize") && expression.kind() == "call" {
        return vec![parametrize(module, expression, load)];
    }
    if callee.kind() != "identifier" || depth > 3 {
        return Vec::new();
    }
    if let Some(function) = module.functions.get(name) {
        return if module.text(*function).contains("parametrize") {
            unreadable("a helper function builds the case list")
        } else {
            Vec::new()
        };
    }
    if let Some(values) = module.constants.get(name) {
        return values
            .iter()
            .flat_map(|value| dims(module, *value, load, depth + 1))
            .collect();
    }
    let Some((from, original)) = module.imports.get(name) else {
        return Vec::new();
    };
    let Some(source) = load(from) else {
        return Vec::new();
    };
    let Ok(tree) = parse(&source) else {
        return unreadable("an imported decorator cannot be parsed");
    };
    let other = Module::new(&source, &tree);
    let builds = |node: &Node<'_>| other.text(*node).contains("parametrize");
    if other.functions.get(original).is_some_and(builds) {
        return unreadable("a helper function builds the case list");
    }
    other
        .constants
        .get(original)
        .map_or_else(Vec::new, |values| {
            values
                .iter()
                .flat_map(|value| dims(&other, *value, load, depth + 1))
                .collect()
        })
}

/// Read one `parametrize` decorator: the names it binds and the values it lists.
fn parametrize(module: &Module<'_>, call: Node<'_>, load: &Load<'_>) -> Dim {
    let positional: Vec<_> = arguments(call)
        .into_iter()
        .filter(|argument| argument.kind() != "keyword_argument")
        .collect();
    let names = positional
        .first()
        .copied()
        .or_else(|| keyword(module, call, "argnames"));
    let names = names.map_or_else(String::new, |node| {
        module
            .text(node)
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(",")
    });
    let values = positional
        .get(1)
        .copied()
        .or_else(|| keyword(module, call, "argvalues"));
    let mut found = values.map_or_else(
        || Err("the case list is missing".to_owned()),
        |node| rows(module, node, load, 0),
    );
    if let (Ok(found), Some(ids)) = (&mut found, keyword(module, call, "ids")) {
        if let Ok(ids) = rows(module, ids, load, 0) {
            for (row, id) in found.iter_mut().zip(ids) {
                row.id = id.value;
            }
        }
    }
    Dim { names, rows: found }
}

struct Scope<'a, 't> {
    module: &'a Module<'t>,
    load: &'a Load<'a>,
    fixtures: HashMap<String, Fixture>,
    /// A generation hook makes every case list of the file unreadable.
    generated: bool,
}

/// What a class or module hands down to the tests inside it.
#[derive(Clone, Default)]
struct Outer<'t> {
    prefix: String,
    marks: Vec<Node<'t>>,
}

impl<'t> Scope<'_, 't> {
    /// Marks named by `pytestmark` in one module or class body.
    fn pytestmark(&self, body: Node<'t>) -> Vec<Node<'t>> {
        let mut marks = Vec::new();
        let mut cursor = body.walk();
        for statement in body.named_children(&mut cursor) {
            let Some(assignment) = statement.named_child(0) else {
                continue;
            };
            if assignment.kind() != "assignment"
                || assignment
                    .child_by_field_name("left")
                    .is_none_or(|left| self.module.text(left) != "pytestmark")
            {
                continue;
            }
            let Some(value) = assignment.child_by_field_name("right") else {
                continue;
            };
            if matches!(value.kind(), "list" | "tuple") {
                let mut cursor = value.walk();
                marks.extend(value.named_children(&mut cursor));
            } else {
                marks.push(value);
            }
        }
        marks
    }

    /// Collect the test functions of a list of statements under their class prefix.
    fn walk(&self, node: Node<'t>, outer: &Outer<'t>, inventory: &mut Inventory) {
        let mut decorators = Vec::new();
        let mut definition = node;
        if node.kind() == "decorated_definition" {
            let mut cursor = node.walk();
            decorators = node
                .named_children(&mut cursor)
                .filter(|child| child.kind() == "decorator")
                .filter_map(|child| child.named_child(0))
                .collect();
            let Some(inner) = node.child_by_field_name("definition") else {
                return;
            };
            definition = inner;
        }
        let name = definition
            .child_by_field_name("name")
            .map(|name| self.module.text(name));
        match (definition.kind(), name) {
            ("function_definition", Some(name)) => {
                if name.starts_with("test") {
                    let name = format!("{}{name}", outer.prefix);
                    let marks = [outer.marks.clone(), decorators].concat();
                    inventory.tests.insert(name, self.test(definition, &marks));
                }
            }
            ("class_definition", Some(name)) => {
                let Some(body) = definition.child_by_field_name("body") else {
                    return;
                };
                let inner = Outer {
                    prefix: format!("{}{name}::", outer.prefix),
                    marks: [outer.marks.clone(), decorators, self.pytestmark(body)].concat(),
                };
                self.walk(body, &inner, inventory);
            }
            _ => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.walk(child, outer, inventory);
                }
            }
        }
    }

    /// The parametrized fixtures a test reaches through its arguments, `usefixtures` and autouse.
    fn requested(&self, function: Node<'t>, marks: &[Node<'t>], direct: &str) -> Vec<String> {
        let mut pending = parameters(self.module, function);
        for mark in marks {
            let text = self.module.text(*mark);
            if text.contains("usefixtures") {
                pending.extend(
                    text.split(['"', '\''])
                        .skip(1)
                        .step_by(2)
                        .map(str::to_owned),
                );
            }
        }
        let autouse = self.fixtures.iter().filter(|(_, fixture)| fixture.autouse);
        pending.extend(autouse.map(|(name, _)| name.clone()));
        let overridden: HashSet<_> = direct.split(',').collect();
        let mut seen = BTreeSet::new();
        let mut parametrized = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if overridden.contains(name.as_str()) || !seen.insert(name.clone()) {
                continue;
            }
            if let Some(fixture) = self.fixtures.get(&name) {
                if let Some(params) = &fixture.params {
                    parametrized.insert(format!("{name} {params}"));
                }
                pending.extend(fixture.requests.iter().cloned());
            }
        }
        parametrized.into_iter().collect()
    }

    /// Expand one test function into its cases.
    fn test(&self, function: Node<'t>, marks: &[Node<'t>]) -> TestFunction {
        let dims: Vec<_> = marks
            .iter()
            .flat_map(|mark| dims(self.module, *mark, self.load, 0))
            .collect();
        let direct = dims
            .iter()
            .map(|dim| dim.names.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let requested = self.requested(function, marks, &direct);
        let mut fingerprint = format!("{}|{}|", self.generated, requested.join(";"));
        for mark in marks {
            fingerprint.push_str(&norm(self.module, *mark));
            fingerprint.push(';');
        }
        let cases = if self.generated {
            Err("a pytest_generate_tests hook builds the cases".to_owned())
        } else if let Some(fixture) = requested.first() {
            let name = fixture.split(' ').next().unwrap_or(fixture);
            Err(format!("it requests the parametrized fixture {name}"))
        } else {
            product(&dims)
        };
        TestFunction { cases, fingerprint }
    }
}

/// Every combination of the decorators' rows, labelled by their indexes in source order.
fn product(dims: &[Dim]) -> Result<Vec<Case>, String> {
    let mut cases = vec![(String::new(), Vec::<String>::new())];
    for dim in dims {
        let rows = dim.rows.as_ref().map_err(Clone::clone)?;
        if rows.is_empty() {
            continue;
        }
        if cases.len().saturating_mul(rows.len()) > MAX_CASES {
            return Err(format!("it has more than {MAX_CASES} cases"));
        }
        cases = cases
            .iter()
            .flat_map(|(label, key)| {
                rows.iter().enumerate().map(move |(index, row)| {
                    let mut label = label.clone();
                    if !label.is_empty() {
                        label.push('.');
                    }
                    label.push_str(&index.to_string());
                    let mut key = key.clone();
                    key.push(format!("{}={}#{}", dim.names, row.value, row.id));
                    (label, key)
                })
            })
            .collect();
    }
    Ok(cases
        .into_iter()
        .map(|(label, mut key)| {
            key.sort();
            Case {
                label: if label.is_empty() { "-".into() } else { label },
                key: key.join("&"),
            }
        })
        .collect())
}

/// Inventory one test source. `conftests` are the enclosing `conftest.py` sources, outermost
/// first; `load` reads another module of the same tree.
pub(super) fn inventory(
    source: &str,
    conftests: &[String],
    load: &Load<'_>,
) -> Result<Inventory, String> {
    let tree = parse(source)?;
    let module = Module::new(source, &tree);
    let mut fixtures = HashMap::new();
    let mut generated = false;
    for conftest in conftests {
        let tree = parse(conftest)?;
        let outer = Module::new(conftest, &tree);
        generated |= outer.functions.contains_key("pytest_generate_tests");
        declared(&outer, tree.root_node(), &mut fixtures);
    }
    for (local, (from, original)) in &module.imports {
        let Some(other) = load(from) else { continue };
        let tree = parse(&other)?;
        let mut found = HashMap::new();
        declared(&Module::new(&other, &tree), tree.root_node(), &mut found);
        if let Some(fixture) = found.remove(original) {
            fixtures.insert(local.clone(), fixture);
        }
    }
    let mut own = HashMap::new();
    declared(&module, tree.root_node(), &mut own);
    let mut inventory = Inventory::default();
    for (name, fixture) in &own {
        if let Some(params) = &fixture.params {
            inventory.fixtures.insert(name.clone(), params.clone());
        }
    }
    fixtures.extend(own);
    let scope = Scope {
        module: &module,
        load,
        fixtures,
        generated: generated || module.functions.contains_key("pytest_generate_tests"),
    };
    let outer = Outer {
        prefix: String::new(),
        marks: scope.pytestmark(tree.root_node()),
    };
    scope.walk(tree.root_node(), &outer, &mut inventory);
    Ok(inventory)
}
