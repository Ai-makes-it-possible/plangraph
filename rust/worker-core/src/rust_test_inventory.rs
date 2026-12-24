//! The one reader of Rust test names: the module-qualified test functions of a source file, as the
//! cargo test harness lists them. A test is a function whose attribute path ends in `test`, so
//! `#[test]` and `#[tokio::test]` alike.
use syn::{Attribute, Item};

/// Whether a function carries a test attribute.
fn is_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|s| s.ident == "test")
    })
}

/// Add the test names of a list of items and of the modules inside them.
fn collect(items: &[Item], path: &mut Vec<String>, names: &mut Vec<String>) {
    for item in items {
        match item {
            Item::Fn(function) if is_test(&function.attrs) => {
                path.push(function.sig.ident.to_string());
                names.push(path.join("::"));
                path.pop();
            }
            Item::Mod(module) => {
                if let Some((_, inner)) = &module.content {
                    path.push(module.ident.to_string());
                    collect(inner, path, names);
                    path.pop();
                }
            }
            _ => {}
        }
    }
}

/// The sorted, deduplicated test names of one source file.
pub fn names(source: &str) -> Result<Vec<String>, String> {
    let file = syn::parse_file(source).map_err(|e| format!("not Rust source: {e}"))?;
    let mut names = Vec::new();
    collect(&file.items, &mut Vec::new(), &mut names);
    names.sort();
    names.dedup();
    Ok(names)
}
