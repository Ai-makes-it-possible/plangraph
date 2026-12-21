use super::*;

const SOURCE: &str = include_str!("../../../../tools/ci_commit_gate.py");
const NAMES: [&str; 2] = ["AUTH_DOOR_PATHS", "GATE_PATHS"];

/// Replace one authority while preserving the matching release's other table.
fn replace(source: &str, name: &str, value: &str) -> String {
    let start = source.find(&format!("\n{name}:")).unwrap();
    let stop = start + source[start..].find("\n)\n").unwrap() + 2;
    format!("{}\n{name} = {value}{}", &source[..start], &source[stop..])
}

/// The two literal tables are required independently and supply Python-style globs.
#[test]
fn offline_gate_reads_both_door_tables_with_legacy_globs() {
    let real = DoorPaths::read(SOURCE).unwrap();
    for path in [
        ".github/config",
        ".github/workflows/tests.yml",
        "rust/x/.gitattributes",
        ".gitattributes",
        "scopes-other",
        "roles/a/b",
        "src/plangraph/nested/auth.py",
    ] {
        assert!(real.matches(path), "{path}");
    }
    assert!(!real.matches("src/example.rs"));

    for (name, peer, path) in [
        (NAMES[0], NAMES[1], ".github/config"),
        (NAMES[1], NAMES[0], ".github/workflows/tests.yml"),
    ] {
        let isolated = replace(SOURCE, peer, "('unrelated/file',)");
        assert!(DoorPaths::read(&isolated).unwrap().matches(path));
        let swapped = replace(&isolated, name, "['unrelated/other']");
        assert!(!DoorPaths::read(&swapped).unwrap().matches(path));

        for invalid in [
            "None",
            "'src/example.rs'",
            "()",
            "[]",
            "('',)",
            "(7,)",
            "('src/example.rs', None)",
            "('/',)",
            "('../src/*.rs',)",
            "('UNKNOWN/*',)",
            "('other/*.rs', './OTHER/*.RS')",
            "('root*',)",
            "('src/example.rs')",
            "('SRC\\\\EXAMPLE.RS',)",
            "('src/*.rs',) + extra",
            "['src/example.rs'",
            "(' src/example.rs',)",
        ] {
            assert!(
                DoorPaths::read(&replace(SOURCE, name, invalid)).is_err(),
                "{name} = {invalid}"
            );
        }
        assert!(DoorPaths::read(&SOURCE.replace(name, "UNRELATED")).is_err());
        let commented = SOURCE.replace(&format!("{name}:"), &format!("{name}: #"));
        assert!(DoorPaths::read(&commented).is_err());
        assert!(DoorPaths::read(&format!("{SOURCE}\n{name} = ('other/*',)\n")).is_err());
        for pattern in [
            "SRC/EXAMPLE.RS",
            "./src/example.rs",
            "SRC/./a\\\\b",
            "src/*.rs",
            "src/e?ample.rs",
            "src/[ex]*.rs",
            "src/[!a-d]*.rs",
            "src/[z-ae]*.rs",
        ] {
            let routes =
                DoorPaths::read(&replace(SOURCE, name, &format!("('{pattern}',)"))).unwrap();
            let path = if pattern.starts_with("SRC/./") {
                "src/a/b"
            } else {
                "src/example.rs"
            };
            assert!(routes.matches(path), "{pattern} vs {path}");
        }
    }

    let classes = replace(
        SOURCE,
        NAMES[1],
        "('test/[!x]/?', 'test/[]a]', 'test/[broken', 'test/*rs', 'test/[z-a]', 'test/[&&]')",
    );
    let doors = DoorPaths::read(&classes).unwrap();
    for path in [
        "test/y/ü",
        "test/]/a",
        "test/]",
        "test/[broken",
        "test/deep/leaf.rs",
        "test/&",
    ] {
        assert!(doors.matches(path), "{path}");
    }
    for path in ["test/x/ü", "test/y/aa", "test/z"] {
        assert!(!doors.matches(path), "{path}");
    }
}

/// Range pruning can expose a class negator that was originally a literal.
#[test]
fn offline_globs_handle_negation_exposed_by_backwards_ranges() {
    for (glob, matches, misses) in [
        ("[c-b!c]", "a", Some("c")),
        ("[z-a!a]", "c", Some("a")),
        ("[z-a!]", "a", None),
        ("[!z-a]", "a", None),
        ("[z-a!-~]", "a", Some("~")),
    ] {
        let source = replace(SOURCE, NAMES[1], &format!("('x/{glob}',)"));
        let doors = DoorPaths::read(&source).unwrap();
        assert!(doors.matches(&format!("x/{matches}")), "{glob}");
        if let Some(path) = misses {
            assert!(!doors.matches(&format!("x/{path}")), "{glob}");
        }
    }
}
