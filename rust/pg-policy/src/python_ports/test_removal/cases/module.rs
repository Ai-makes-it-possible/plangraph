//! One parsed Python module and the names it binds outside function bodies.
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Parser, Tree};

const MUTATORS: &[&str] = &[
    "append", "extend", "insert", "remove", "pop", "clear", "sort", "reverse", "update",
];

/// One parsed module with the names it binds outside function bodies.
pub(super) struct Module<'t> {
    pub source: &'t str,
    pub constants: HashMap<String, Vec<Node<'t>>>,
    pub mutated: HashSet<String>,
    /// Local name to the imported module and its name there.
    pub imports: HashMap<String, (String, String)>,
    pub functions: HashMap<String, Node<'t>>,
}

impl<'t> Module<'t> {
    /// Read the top-level names of one module.
    pub(super) fn new(source: &'t str, tree: &'t Tree) -> Self {
        let mut module = Module {
            source,
            constants: HashMap::new(),
            mutated: HashSet::new(),
            imports: HashMap::new(),
            functions: HashMap::new(),
        };
        module.bind(tree.root_node());
        module
    }

    /// The source text of one node.
    pub(super) fn text(&self, node: Node<'_>) -> &'t str {
        &self.source[node.byte_range()]
    }

    /// Remember what a top-level assignment gives a name.
    fn bind(&mut self, node: Node<'t>) {
        match node.kind() {
            "function_definition" => {
                if let Some(name) = node.child_by_field_name("name") {
                    self.functions.insert(self.text(name).to_owned(), node);
                }
                return;
            }
            "class_definition" => return,
            "assignment" => {
                let left = node.child_by_field_name("left");
                let right = node.child_by_field_name("right");
                match (left, right) {
                    (Some(left), Some(right)) if left.kind() == "identifier" => self
                        .constants
                        .entry(self.text(left).to_owned())
                        .or_default()
                        .push(right),
                    (Some(left), _) if left.kind() == "subscript" => {
                        if let Some(value) = left.child_by_field_name("value") {
                            self.mutated.insert(self.text(value).to_owned());
                        }
                    }
                    _ => {}
                }
            }
            "augmented_assignment" => {
                if let Some(left) = node.child_by_field_name("left") {
                    self.mutated.insert(self.text(left).to_owned());
                }
            }
            "call" => {
                if let Some(function) = node.child_by_field_name("function") {
                    if let (Some(object), Some(attribute)) = (
                        function.child_by_field_name("object"),
                        function.child_by_field_name("attribute"),
                    ) {
                        if MUTATORS.contains(&self.text(attribute)) {
                            self.mutated.insert(self.text(object).to_owned());
                        }
                    }
                }
            }
            "import_from_statement" => {
                if let Some(from) = node.child_by_field_name("module_name") {
                    let from = self.text(from).trim_start_matches('.').to_owned();
                    let mut cursor = node.walk();
                    for name in node.children_by_field_name("name", &mut cursor) {
                        let original = name.child_by_field_name("name").unwrap_or(name);
                        let local = name.child_by_field_name("alias").unwrap_or(original);
                        self.imports.insert(
                            self.text(local).to_owned(),
                            (from.clone(), self.text(original).to_owned()),
                        );
                    }
                }
                return;
            }
            _ => {}
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.bind(child);
        }
    }
}

/// Parse one module.
pub(super) fn parse(source: &str) -> Result<Tree, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .map_err(|error| error.to_string())?;
    let tree = parser.parse(source, None).ok_or("Python parse failed")?;
    if tree.root_node().has_error() {
        return Err("not valid Python".into());
    }
    Ok(tree)
}

/// The positional arguments of a call.
pub(super) fn arguments<'t>(call: Node<'t>) -> Vec<Node<'t>> {
    let Some(list) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    let mut cursor = list.walk();
    list.named_children(&mut cursor)
        .filter(|node| node.kind() != "comment")
        .collect()
}

/// The value of a keyword argument of a call.
pub(super) fn keyword<'t>(module: &Module<'_>, call: Node<'t>, name: &str) -> Option<Node<'t>> {
    arguments(call).into_iter().find_map(|argument| {
        (argument.kind() == "keyword_argument"
            && argument
                .child_by_field_name("name")
                .is_some_and(|key| module.text(key) == name))
        .then(|| argument.child_by_field_name("value"))
        .flatten()
    })
}
