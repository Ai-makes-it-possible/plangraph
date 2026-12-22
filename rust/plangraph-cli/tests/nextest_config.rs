//! Both Cargo workspaces hand `rust/.config/nextest.toml` to nextest, which refuses a filter for a package or
//! binary that the workspace lacks: the file's filters name tests only.
#[path = "../../test_support/cargo_manifest.rs"]
mod cargo_manifest;

/// Collect the text of every `filter` and `default-filter` below `table`.
fn filters<'a>(table: &'a toml::Table, found: &mut Vec<&'a str>) {
    for (key, value) in table {
        match value {
            toml::Value::String(text) if key == "filter" || key == "default-filter" => {
                found.push(text);
            }
            toml::Value::Table(inner) => filters(inner, found),
            toml::Value::Array(items) => {
                for inner in items.iter().filter_map(toml::Value::as_table) {
                    filters(inner, found);
                }
            }
            _ => {}
        }
    }
}

/// The number of filters in a nextest configuration, and every predicate in them that is not `test(...)`.
fn predicates(config: &str) -> (usize, Vec<String>) {
    let table: toml::Table = toml::from_str(config).unwrap();
    let mut found = Vec::new();
    filters(&table, &mut found);
    let call = regex::Regex::new(r"([A-Za-z_]+)\s*\(").unwrap();
    // A `/regex/` argument is a pattern: its brackets and names are no calls.
    let pattern = regex::Regex::new(r"\(\s*/(\\.|[^/\\])*/\s*\)").unwrap();
    let text = pattern.replace_all(&found.join(" | "), "()").into_owned();
    let unbalanced = text.matches('(').count() != text.matches(')').count();
    let others = call
        .captures_iter(&text)
        .map(|found| found[1].to_owned())
        .filter(|name| !["test", "not", "and", "or"].contains(&name.as_str()))
        .chain(unbalanced.then(|| "unbalanced".to_owned()))
        .collect();
    (found.len(), others)
}

#[test]
fn the_shared_nextest_filters_name_only_tests() {
    let path = cargo_manifest::manifest_dir().join("../.config/nextest.toml");
    let (filters, others) = predicates(&std::fs::read_to_string(path).unwrap());
    assert!(filters > 0, "no filter was read");
    assert_eq!(others, Vec::<String>::new());
}

#[test]
fn a_filter_for_a_package_or_binary_is_refused() {
    for predicate in ["package", "binary", "deps", "rdeps"] {
        let config = format!(
            "[[profile.ci.overrides]]\nfilter = \"test(=a) | {predicate}(plangraph-cli)\"\nretries = 1\n"
        );
        assert_eq!(predicates(&config), (1, vec![predicate.to_owned()]));
    }
    assert_eq!(predicates("default-filter = 'test(=a'").1, ["unbalanced"]);
    assert!(predicates("default-filter = 'test(/a(b)/)'").1.is_empty());
}
