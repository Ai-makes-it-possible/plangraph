//! The one reader of Rust test names: the module-qualified test functions of a source file, as the
//! cargo test harness lists them. A test is a function whose attribute path ends in `test`, so
//! `#[test]` and `#[tokio::test]` alike.
use syn::{Attribute, Item};

/// One test function with the lines it covers, from its `fn` to its closing brace.
pub struct RustTest {
    pub name: String,
    pub first_line: usize,
    pub last_line: usize,
}

/// Whether a function carries a test attribute.
fn is_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|s| s.ident == "test")
    })
}

/// Add the tests of a list of items and of the modules inside them.
fn collect(items: &[Item], path: &mut Vec<String>, tests: &mut Vec<RustTest>) {
    for item in items {
        match item {
            Item::Fn(function) if is_test(&function.attrs) => {
                path.push(function.sig.ident.to_string());
                tests.push(RustTest {
                    name: path.join("::"),
                    first_line: function.sig.fn_token.span.start().line,
                    last_line: function.block.brace_token.span.close().end().line,
                });
                path.pop();
            }
            Item::Mod(module) => {
                if let Some((_, inner)) = &module.content {
                    path.push(module.ident.to_string());
                    collect(inner, path, tests);
                    path.pop();
                }
            }
            _ => {}
        }
    }
}

/// Every test function of one source file, in source order.
pub fn tests(source: &str) -> Result<Vec<RustTest>, String> {
    let file = syn::parse_file(source).map_err(|e| format!("not Rust source: {e}"))?;
    let mut tests = Vec::new();
    collect(&file.items, &mut Vec::new(), &mut tests);
    Ok(tests)
}

/// The sorted, deduplicated test names of one source file.
pub fn names(source: &str) -> Result<Vec<String>, String> {
    let mut names: Vec<_> = tests(source)?.into_iter().map(|test| test.name).collect();
    names.sort();
    names.dedup();
    Ok(names)
}
