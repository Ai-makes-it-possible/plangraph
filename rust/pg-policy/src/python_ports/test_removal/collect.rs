//! Extract collection-relevant Python definitions without importing candidate code.
use super::cases::{children, expand, text, Case};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::{Node, Parser};

#[derive(Clone, Debug)]
pub(super) struct Import {
    pub module: String,
    pub member: String,
}

#[derive(Default)]
pub(super) struct Inventory {
    pub tests: BTreeMap<String, Test>,
    pub fixtures: BTreeMap<String, Fixture>,
    pub imports: BTreeMap<String, Import>,
    pub bindings: BTreeMap<String, Binding>,
    pub hooks: Vec<Binding>,
}

#[derive(Debug)]
pub(super) struct Test {
    pub cases: Result<Vec<Case>, String>,
    pub collection: Binding,
    pub fixtures: Vec<String>,
}

pub(super) struct Fixture {
    pub collection: Binding,
    pub dependencies: Vec<String>,
    pub parametrized: bool,
    pub autouse: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Binding {
    pub signature: String,
    pub names: BTreeSet<String>,
}

impl Binding {
    /// Collect tokens without insignificant trivia and track referenced bindings.
    fn syntax(&mut self, node: Node<'_>, source: &str) {
        if node.kind() == "comment" {
            return;
        }
        if node.kind() == "identifier" {
            self.names.insert(text(node, source).into());
        }
        if node.child_count() == 0 || matches!(node.kind(), "string" | "concatenated_string") {
            let token = text(node, source);
            self.signature.push_str(&format!("{}:{token}", token.len()));
        } else {
            for child in node.children(&mut node.walk()) {
                self.syntax(child, source);
            }
        }
    }
}

/// Identify the function or alias addressed by a decorator expression.
fn decorator_name<'a>(decorator: Node<'_>, source: &'a str) -> &'a str {
    text(
        decorator
            .child_by_field_name("function")
            .unwrap_or(decorator),
        source,
    )
}

/// Read ordinary Python parameter names needed to resolve fixture dependencies.
fn arguments(function: Node<'_>, source: &str) -> Vec<String> {
    function
        .child_by_field_name("parameters")
        .into_iter()
        .flat_map(children)
        .filter_map(|arg| {
            let name = if arg.kind() == "identifier" {
                arg
            } else {
                arg.child_by_field_name("name")
                    .or_else(|| arg.named_child(0))?
            };
            (name.kind() == "identifier" && !matches!(text(name, source), "self" | "cls"))
                .then(|| text(name, source).to_owned())
        })
        .collect()
}

/// Record imported bindings and preserve their source module and alias.
fn imports(statement: Node<'_>, source: &str, output: &mut BTreeMap<String, Import>) {
    let module = statement.child_by_field_name("module_name");
    for item in children(statement)
        .into_iter()
        .filter(|item| Some(*item) != module)
    {
        let original = item.child_by_field_name("name").unwrap_or(item);
        let name = text(original, source);
        let (module, member) = match module {
            Some(module) => (text(module, source), name),
            None => (name, ""),
        };
        let alias = item.child_by_field_name("alias").map_or_else(
            || name.split('.').next().unwrap_or(name),
            |alias| text(alias, source),
        );
        output.insert(
            alias.into(),
            Import {
                module: module.into(),
                member: member.into(),
            },
        );
    }
}

/// Track only unconditional, single bindings as statically enumerable constants.
fn globals<'a>(
    root: Node<'a>,
    source: &str,
    inventory: &mut Inventory,
) -> BTreeMap<String, Node<'a>> {
    let mut constants = BTreeMap::new();
    let mut uncertain = BTreeSet::new();
    for statement in children(root) {
        if matches!(
            statement.kind(),
            "import_statement" | "import_from_statement"
        ) {
            imports(statement, source, &mut inventory.imports);
            continue;
        }
        let expression = statement
            .named_child(0)
            .filter(|_| statement.kind() == "expression_statement");
        let assignment = expression.filter(|node| node.kind() == "assignment");
        let left = assignment.and_then(|node| node.child_by_field_name("left"));
        let simple = left.filter(|left| left.kind() == "identifier");
        let mut binding = Binding::default();
        binding.syntax(statement, source);
        if let Some(name) = simple.map(|left| text(left, source)) {
            if let Some(value) = assignment.and_then(|node| node.child_by_field_name("right")) {
                if constants.insert(name.into(), value).is_some() {
                    uncertain.insert(name.to_owned());
                }
            }
            if matches!(name, "pytestmark" | "pytest_plugins") {
                inventory.hooks.push(binding.clone());
            }
            inventory.bindings.insert(name.into(), binding);
        } else if matches!(
            statement.kind(),
            "expression_statement"
                | "delete_statement"
                | "if_statement"
                | "try_statement"
                | "with_statement"
                | "for_statement"
                | "while_statement"
                | "match_statement"
        ) {
            // A mutation or conditional binding prevents literal resolution.
            uncertain.extend(binding.names.iter().cloned());
            for name in &binding.names {
                let entry = inventory.bindings.entry(name.clone()).or_default();
                entry.signature.push_str(&binding.signature);
                entry.names.extend(binding.names.iter().cloned());
            }
        }
    }
    constants.retain(|name, _| !uncertain.contains(name) && !inventory.imports.contains_key(name));
    constants
}

struct Scan<'a, 'tree> {
    source: &'a str,
    constants: BTreeMap<String, Node<'tree>>,
    inventory: Inventory,
}

impl<'tree> Scan<'_, 'tree> {
    /// Read definitions in module and class suites, including uncertain conditional definitions.
    fn scope(
        &mut self,
        scope: Node<'tree>,
        prefix: &str,
        inherited: &[Node<'tree>],
        conditional: bool,
    ) {
        for definition in children(scope) {
            if matches!(
                definition.kind(),
                "if_statement"
                    | "elif_clause"
                    | "else_clause"
                    | "try_statement"
                    | "except_clause"
                    | "finally_clause"
                    | "with_statement"
                    | "for_statement"
                    | "while_statement"
                    | "match_statement"
                    | "case_clause"
                    | "block"
            ) {
                self.scope(definition, prefix, inherited, true);
                continue;
            }
            let Some(item) = (if definition.kind() == "decorated_definition" {
                definition.child_by_field_name("definition")
            } else {
                Some(definition)
            }) else {
                continue;
            };
            let Some(name) = item
                .child_by_field_name("name")
                .map(|node| text(node, self.source))
            else {
                continue;
            };
            let decorators: Vec<_> = inherited
                .iter()
                .copied()
                .chain(
                    children(definition)
                        .into_iter()
                        .filter(|node| node.kind() == "decorator")
                        .filter_map(|node| node.named_child(0)),
                )
                .collect();
            if item.kind() == "class_definition" {
                if let Some(body) = item.child_by_field_name("body") {
                    self.scope(body, &format!("{prefix}{name}::"), &decorators, conditional);
                }
            } else if item.kind() == "function_definition" {
                self.function(item, name, prefix, &decorators, conditional);
            }
        }
    }

    /// Retain the last unconditional definition and the uncertainty of conditional definitions.
    fn function(
        &mut self,
        item: Node<'tree>,
        name: &str,
        prefix: &str,
        decorators: &[Node<'tree>],
        conditional: bool,
    ) {
        let mut collection = Binding::default();
        let mut dependencies = arguments(item, self.source);
        for decorator in decorators {
            collection.syntax(*decorator, self.source);
            if decorator_name(*decorator, self.source).ends_with(".usefixtures") {
                if let Some(args) = decorator.child_by_field_name("arguments") {
                    dependencies.extend(
                        children(args)
                            .into_iter()
                            .filter_map(|node| super::strings::string(node, self.source).ok()),
                    );
                }
            }
        }
        if name.starts_with("pytest_")
            && matches!(
                name,
                "pytest_generate_tests"
                    | "pytest_pycollect_makeitem"
                    | "pytest_collect_file"
                    | "pytest_pycollect_makemodule"
            )
        {
            collection.syntax(item, self.source);
            self.inventory.hooks.push(collection);
            return;
        }
        let fixture = decorators.iter().find(|node| {
            let spelling = decorator_name(**node, self.source);
            let imported = self.inventory.imports.get(spelling);
            spelling == "fixture"
                || spelling.ends_with(".fixture")
                || imported
                    .is_some_and(|source| source.module == "pytest" && source.member == "fixture")
        });
        if let Some(decorator) = fixture {
            let mut fixture_name = name.to_owned();
            let mut autouse = false;
            let mut parametrized = conditional;
            if let Some(args) = decorator.child_by_field_name("arguments") {
                for arg in children(args) {
                    let Some(key) = arg.child_by_field_name("name") else {
                        continue;
                    };
                    let Some(value) = arg.child_by_field_name("value") else {
                        continue;
                    };
                    match text(key, self.source) {
                        "params" => parametrized |= value.kind() != "none",
                        "autouse" => autouse = value.kind() != "false",
                        "name" => {
                            if let Ok(alias) = super::strings::string(value, self.source) {
                                fixture_name = alias;
                            }
                        }
                        _ => {}
                    }
                }
            }
            self.inventory.fixtures.insert(
                fixture_name,
                Fixture {
                    collection,
                    dependencies,
                    parametrized,
                    autouse,
                },
            );
            return;
        }
        if !name.starts_with("test_") {
            if prefix.is_empty() {
                collection.syntax(item, self.source);
                self.inventory.bindings.insert(name.into(), collection);
            }
            return;
        }
        let mut axes = Vec::new();
        let mut opaque = conditional;
        for decorator in decorators {
            let spelling = decorator_name(*decorator, self.source);
            if spelling == "parametrize" || spelling.ends_with(".parametrize") {
                axes.push(*decorator);
            } else {
                opaque |=
                    !spelling.starts_with("pytest.mark.") || spelling.ends_with(".usefixtures");
            }
        }
        let cases = if opaque {
            Err("dynamic Python collection".into())
        } else {
            expand(&axes, self.source, &self.constants)
        };
        if let Ok(cases) = &cases {
            if cases.is_empty() {
                dependencies.clear();
            }
            dependencies.retain(|name| {
                !cases
                    .iter()
                    .any(|case| case.binding.iter().any(|(label, _)| label == name))
            });
        }
        let key = format!("{prefix}{name}");
        if conditional {
            if let Some(previous) = self.inventory.tests.get(&key) {
                collection
                    .signature
                    .push_str(&previous.collection.signature);
                collection
                    .names
                    .extend(previous.collection.names.iter().cloned());
                dependencies.extend(previous.fixtures.iter().cloned());
            }
        }
        self.inventory.tests.insert(
            key,
            Test {
                cases,
                collection,
                fixtures: dependencies,
            },
        );
    }
}

/// Parse one immutable Python blob and preserve its collection metadata.
pub(super) fn inventory(source: &str) -> Result<Inventory, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .map_err(|error| error.to_string())?;
    let tree = parser
        .parse(source, None)
        .ok_or("Python test source could not be parsed")?;
    let root = tree.root_node();
    if root.has_error() {
        return Err("Python test source contains a syntax error".into());
    }
    let mut inventory = Inventory::default();
    let constants = globals(root, source, &mut inventory);
    let mut scan = Scan {
        source,
        constants,
        inventory,
    };
    scan.scope(root, "", &[], false);
    Ok(scan.inventory)
}
