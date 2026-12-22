//! Verify a table row points to a unique test and an adjacent Rust case marker.
use std::{collections::BTreeSet, path::Path};
use syn::{spanned::Spanned, visit::Visit, Attribute, Expr, Item, ItemFn, Meta, Stmt};

/// Keep only tests whose attributes statically guarantee ordinary test execution.
fn active(attributes: &[Attribute]) -> bool {
    attributes.iter().all(|attribute| match &attribute.meta {
        Meta::List(list) if list.path.is_ident("cfg") => list
            .parse_args::<syn::Path>()
            .is_ok_and(|path| path.is_ident("test")),
        _ => !attribute.path().is_ident("ignore") && !attribute.path().is_ident("cfg_attr"),
    })
}

/// Check conventional out-of-line module declarations on the path to a source file.
pub(super) fn enclosing_modules(root: &Path, revision: &str, file: &str) -> Result<(), String> {
    // A top-level integration test is a harness root. Library modules and integration
    // support modules can be switched off in a separate file.
    let Some((package, relative)) = file.split_once("/src/").or_else(|| {
        file.split_once("/tests/")
            .filter(|(_, relative)| relative.contains('/'))
    }) else {
        return Ok(());
    };
    let folder = if file.contains("/src/") {
        "src"
    } else {
        "tests"
    };
    let mut nested = Path::new(relative);
    loop {
        let parent = nested.parent().unwrap_or_else(|| Path::new(""));
        let stem = nested
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("invalid Rust module path")?;
        let (directory, member) = if stem == "mod" {
            let Some(member) = parent.file_name().and_then(|s| s.to_str()) else {
                break;
            };
            (parent.parent().unwrap_or_else(|| Path::new("")), member)
        } else {
            (parent, stem)
        };
        if directory.as_os_str().is_empty() && matches!(member, "lib" | "main") {
            break;
        }
        let prefix = format!("{package}/{folder}/");
        let path = directory
            .to_str()
            .ok_or("invalid enclosing Rust directory")?;
        let candidates = if path.is_empty() {
            vec![format!("{prefix}lib.rs"), format!("{prefix}main.rs")]
        } else {
            vec![
                format!("{prefix}{path}.rs"),
                format!("{prefix}{path}/mod.rs"),
            ]
        };
        for candidate in candidates {
            if let Some(source) = super::read_blob(root, revision, &candidate)? {
                let module =
                    syn::parse_file(&source).map_err(|error| format!("{candidate}: {error}"))?;
                if module.items.iter().any(|item| {
                    matches!(item, Item::Mod(declaration) if declaration.ident == member
                        && declaration.content.is_none() && !(active(&declaration.attrs) && active(&module.attrs)))
                }) {
                    return Err(format!("{candidate}: disabled or unproven Rust module {member}"));
                }
            }
        }
        if directory.as_os_str().is_empty() {
            break;
        }
        nested = directory;
    }
    Ok(())
}

/// Resolve module-qualified test functions within the committed source file.
fn functions<'a>(items: &'a [Item], name: &[&str], matches: &mut Vec<&'a ItemFn>) {
    for item in items {
        match item {
            Item::Fn(function) if name.len() == 1 && function.sig.ident == name[0] => {
                if active(&function.attrs)
                    && function.attrs.iter().any(|attr| {
                        let path = attr.path();
                        path.is_ident("test")
                            || (path.segments.len() == 2
                                && matches!(
                                    path.segments[0].ident.to_string().as_str(),
                                    "tokio" | "async_std"
                                )
                                && path.segments[1].ident == "test")
                    })
                {
                    matches.push(function);
                }
            }
            Item::Mod(module)
                if name.len() > 1 && module.ident == name[0] && active(&module.attrs) =>
            {
                if let Some((_, items)) = &module.content {
                    functions(items, &name[1..], matches);
                }
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct Rows {
    lines: BTreeSet<usize>,
    literals: Vec<std::ops::RangeInclusive<usize>>,
}

impl<'ast> Visit<'ast> for Rows {
    /// Record concrete statement starts with their source spans.
    fn visit_stmt(&mut self, item: &'ast Stmt) {
        self.lines.insert(item.span().start().line);
        syn::visit::visit_stmt(self, item);
    }

    /// Record expressions used as case-table rows and literal token spans.
    fn visit_expr(&mut self, expr: &'ast Expr) {
        let span = expr.span();
        self.lines.insert(span.start().line);
        if matches!(expr, Expr::Lit(_)) {
            self.literals.push(span.start().line..=span.end().line);
        }
        syn::visit::visit_expr(self, expr);
    }
}

/// Check the test attribute, module path, marker uniqueness and adjacent syntax.
pub(super) fn verify(source: &str, name: &str, marker: &str) -> Result<(), String> {
    let file = syn::parse_file(source).map_err(|error| error.to_string())?;
    let mut matched = Vec::new();
    if active(&file.attrs) {
        functions(
            &file.items,
            &name.split("::").collect::<Vec<_>>(),
            &mut matched,
        );
    }
    let [function] = matched.as_slice() else {
        return Err(format!(
            "expected one active Rust test {name} with parity marker {marker}"
        ));
    };
    let mut rows = Rows::default();
    rows.visit_block(&function.block);
    let expected = format!("// parity-case: {marker}");
    let brace = function.block.brace_token.span;
    let markers = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let number = index + 1;
            (line.trim() == expected
                && number > brace.open().end().line
                && number < brace.close().start().line
                && !rows.literals.iter().any(|span| span.contains(&number)))
            .then_some(number)
        })
        .collect::<Vec<_>>();
    if let [line] = markers.as_slice() {
        if rows.lines.contains(&(line + 1)) {
            return Ok(());
        }
    }
    Err(format!(
        "expected one adjacent parity marker {marker} in Rust test {name}"
    ))
}
