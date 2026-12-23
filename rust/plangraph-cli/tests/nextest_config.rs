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
    // The argument of `test` is a closed `/regex/` or a text up to the first bracket without a backslash.
    let matcher = regex::Regex::new(
        r"\btest\s*\((?:\s*/(?:\\.|[^/\\])*/\s*|\s*(?:\\.|[^\\)/\s])(?:\\.|[^\\)])*)\)",
    )
    .unwrap();
    let mut others = Vec::new();
    for filter in &found {
        let text = matcher.replace_all(filter, "test()");
        let names = call.captures_iter(&text).map(|found| found[1].to_owned());
        others.extend(names.filter(|name| !["test", "not", "and", "or"].contains(&name.as_str())));
        // The depth never falls below zero and ends at zero, for each filter by itself.
        let depth = text.chars().try_fold(0_usize, |depth, sign| match sign {
            '(' => Some(depth + 1),
            ')' => depth.checked_sub(1),
            _ => Some(depth),
        });
        others.extend((depth != Some(0)).then(|| "unbalanced".to_owned()));
    }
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
    for open in ["test(=a", "test(/()"] {
        let config = format!("default-filter = '{open}'");
        assert_eq!(predicates(&config).1, ["unbalanced"], "{open}");
    }
    assert_eq!(
        predicates("default-filter = 'test(=a)) | (test(=b)'").1,
        ["unbalanced"]
    );
    let pair = "[a]\nfilter = 'test(=a'\n[b]\nfilter = 'test(=b))'\n";
    assert_eq!(predicates(pair).1, ["unbalanced", "unbalanced"]);
    for valid in [r"test(/a(b)/)", r"test(=\)\)123(() | not test(package(\))"] {
        assert!(
            predicates(&format!("default-filter = '{valid}'"))
                .1
                .is_empty(),
            "{valid}"
        );
    }
}
