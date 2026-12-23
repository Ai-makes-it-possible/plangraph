use super::*;

#[test]
fn writer_docs_map_shared_parity() {
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/writer_docs_map.json")).unwrap();
    for case in cases["globs"].as_array().unwrap() {
        let rx = docs_map::glob_to_regex(case[0].as_str().unwrap()).unwrap();
        assert_eq!(
            rx.is_match(case[1].as_str().unwrap()),
            case[2].as_bool().unwrap(),
            "{case}"
        );
    }
    for case in cases["maps"].as_array().unwrap() {
        let (date, rules, errors) = docs_map::parse_docs_map(case[0].as_str().unwrap());
        assert_eq!(
            serde_json::json!(date.map(|d| d.to_string())),
            case[1],
            "{case}"
        );
        assert_eq!(serde_json::json!(rules), case[2], "{case}");
        let classes: Vec<_> = errors
            .iter()
            .map(|e| e.split_once(": ").unwrap().1.split(':').next().unwrap())
            .collect();
        assert_eq!(serde_json::json!(classes), case[3], "{case}");
    }
}

fn record(f: &Fixture, files: &[(&str, &str)]) {
    for (path, text) in files {
        let full = f.tree.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }
    git(&f.tree, &["add", "."]).unwrap();
    f.commit("fixture\n\nChangelog: skip (docs-map test)\nWriter: test");
}

#[test]
fn finalize_docs_map_pass_missing_and_alternative_doc() {
    for files in [
        vec![("src/a.rs", "code")],
        vec![
            (".docs-map", "src/** -> docs/a.md, docs/b.md"),
            ("src/a.rs", "code"),
            ("docs/b.md", "doc"),
        ],
    ] {
        let f = Fixture::new();
        record(&f, &files);
        assert!(check_result(&f.repo, &f.tree, &f.ws).is_ok());
    }
}

#[test]
fn finalize_docs_map_hold_names_all_pairs_and_blocks_export() {
    struct Never;
    impl ContentGate for Never {
        fn check(&self, _: &RepoEntry, _: &str, _: &str) -> Result<(), WriterError> {
            panic!("publication must not run on HOLD");
        }
    }
    let f = Fixture::new();
    f.commit("safe\n\nWriter: test");
    let checked = check_result(&f.repo, &f.tree, &f.ws).unwrap();
    record(
        &f,
        &[
            (
                ".docs-map",
                "src/** -> docs/a.md, docs/b.md\nlib/* -> docs/lib.md",
            ),
            ("src/a.rs", "code"),
            ("lib/b.rs", "code"),
        ],
    );
    let error = check_result(&f.repo, &f.tree, &f.ws)
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("HOLD gate docs-map:"), "{error}");
    assert!(
        error.contains("src/a.rs -> docs/a.md, docs/b.md"),
        "{error}"
    );
    assert!(error.contains("lib/b.rs -> docs/lib.md"), "{error}");
    let refs = git(Path::new(&f.repo.root), &["show-ref"]).unwrap();
    let mut blobs = crate::writer_blob::LocalBlobStore::open(&f._dir.path().join("blobs")).unwrap();
    let error = export_result(&f.repo, &checked, "docs-map", &Never, &mut blobs).unwrap_err();
    assert!(error.to_string().starts_with("HOLD gate docs-map:"));
    assert_eq!(git(Path::new(&f.repo.root), &["show-ref"]).unwrap(), refs);
}

#[test]
fn finalize_docs_map_malformed_and_enforcement_dates() {
    for (text, passes, detail) in [
        (
            "# comment\nbroken rule",
            false,
            ".docs-map:2: malformed rule",
        ),
        (
            "# enforce-after: invalid",
            false,
            "malformed enforce-after date",
        ),
        (
            "# enforce-after: 2000-01-01\nsrc/** -> docs/a.md",
            false,
            "src/a.rs -> docs/a.md",
        ),
        ("# enforce-after: 9999-12-31\nsrc/** -> docs/a.md", true, ""),
    ] {
        let f = Fixture::new();
        record(&f, &[(".docs-map", text), ("src/a.rs", "code")]);
        let result = check_result(&f.repo, &f.tree, &f.ws);
        assert_eq!(result.is_ok(), passes, "{result:?}");
        if !passes {
            assert!(result.unwrap_err().to_string().contains(detail));
        }
    }
}

#[test]
fn writer_docs_map_uses_committed_head_and_merge_base_with_date_boundary() {
    let f = Fixture::new();
    record(
        &f,
        &[(
            ".docs-map",
            "# enforce-after: 2026-11-08\nsrc/** -> docs/a.md",
        )],
    );
    let base = git(&f.tree, &["rev-parse", "HEAD"]).unwrap();
    record(&f, &[("src/a.rs", "code")]);
    let head = git(&f.tree, &["rev-parse", "HEAD"]).unwrap();
    git(&f.tree, &["checkout", "-b", "lane/other", &base]).unwrap();
    record(
        &f,
        &[
            (".docs-map", "# not the head policy"),
            ("docs/a.md", "outside range"),
        ],
    );
    let other = git(&f.tree, &["rev-parse", "HEAD"]).unwrap();
    for (day, passes) in [(7, true), (8, false), (9, false)] {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 11, day).unwrap();
        assert_eq!(
            docs_map::check_on(&f.tree, &other, &head, today).is_ok(),
            passes
        );
    }
    assert!(docs_map::check(&f.tree, "missing-ref", &head).is_err());
}

#[test]
fn finalize_docs_map_accepts_a_new_item_fragment() {
    for (source, reference, area) in [
        ("tools/helper.rs", "CONTRIBUTING.md", "contributing"),
        ("src/keeper.rs", "docs/KEEPER.md", "keeper"),
        ("src/spawner.rs", "docs/SPAWNER.md", "spawner"),
    ] {
        let f = Fixture::new();
        let mapping = format!("{source} -> {reference}\n");
        let fragment = format!("docs/{area}/DOCS-FRAGMENT.md");
        record(
            &f,
            &[
                (".docs-map", &mapping),
                (source, "code"),
                (&fragment, "doc"),
            ],
        );
        assert!(check_result(&f.repo, &f.tree, &f.ws).is_ok());
    }
}

#[test]
fn finalize_docs_map_rejects_fragments_that_do_not_cover_the_rule() {
    for (name, mapping, source, fragment) in [
        (
            "wrong area",
            "src/keeper.rs -> docs/KEEPER.md\n",
            "src/keeper.rs",
            "docs/spawner/DOCS-FRAGMENT.md",
        ),
        (
            "nested path",
            "src/keeper.rs -> docs/KEEPER.md\n",
            "src/keeper.rs",
            "docs/keeper/nested/DOCS-FRAGMENT.md",
        ),
        (
            "lowercase name",
            "src/keeper.rs -> docs/KEEPER.md\n",
            "src/keeper.rs",
            "docs/keeper/fragment.md",
        ),
        (
            "unknown area",
            "src/keeper.rs -> docs/KEEPER.md\n",
            "src/keeper.rs",
            "docs/other/DOCS-FRAGMENT.md",
        ),
    ] {
        let f = Fixture::new();
        record(
            &f,
            &[(".docs-map", mapping), (source, "code"), (fragment, "doc")],
        );
        let error = check_result(&f.repo, &f.tree, &f.ws)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("src/keeper.rs -> docs/KEEPER.md"),
            "{name}: {error}"
        );
    }
}

#[test]
fn finalize_docs_map_rejects_a_modified_existing_fragment() {
    let f = Fixture::new();
    record(
        &f,
        &[
            (".docs-map", "src/keeper.rs -> docs/KEEPER.md\n"),
            ("docs/keeper/DOCS-FRAGMENT.md", "first"),
        ],
    );
    let base = git(&f.tree, &["rev-parse", "HEAD"]).unwrap();
    record(
        &f,
        &[
            ("src/keeper.rs", "code"),
            ("docs/keeper/DOCS-FRAGMENT.md", "edited, not added"),
        ],
    );
    let head = git(&f.tree, &["rev-parse", "HEAD"]).unwrap();
    let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 24).unwrap();
    let error = docs_map::check_on(&f.tree, base.trim(), head.trim(), today).unwrap_err();
    assert!(error.contains("src/keeper.rs -> docs/KEEPER.md"), "{error}");
}

#[test]
fn test_repo_mirror_docs_mapping_is_crate_only() {
    let rules = docs_map::checkout_rules(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .as_path(),
    )
    .unwrap();
    let mirror_rules: Vec<_> = rules
        .iter()
        .filter(|(_, docs)| docs.iter().any(|doc| doc == "docs/repo-mirror.md"))
        .collect();
    assert_eq!(
        mirror_rules,
        [&("rust/pg-ctx/**".into(), vec!["docs/repo-mirror.md".into()])]
    );
    let matcher = docs_map::glob_to_regex(&mirror_rules[0].0).unwrap();
    for path in [
        "rust/Cargo.toml",
        "rust/Cargo.lock",
        "rust/pg-probe/src/lib.rs",
    ] {
        assert!(!matcher.is_match(path), "{path}");
    }
}

#[test]
fn test_workspace_manifests_never_map_to_single_crate_docs() {
    let rules = docs_map::checkout_rules(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .as_path(),
    )
    .unwrap();
    for (pattern, docs) in rules {
        let matcher = docs_map::glob_to_regex(&pattern).unwrap();
        if ["rust/Cargo.toml", "rust/Cargo.lock"]
            .iter()
            .any(|path| matcher.is_match(path))
        {
            assert!(
                docs.iter()
                    .all(|doc| matches!(doc.as_str(), "README.md" | "CONTRIBUTING.md")),
                "{pattern}: {docs:?}"
            );
        }
    }
}

/// Judge one change of `src/lib.rs` whose rule asks for `docs/a.md`, without that document.
fn module_list_check(
    base: &[(&str, &str)],
    head: &[(&str, &str)],
    removed: &[&str],
) -> Result<(), String> {
    let f = Fixture::new();
    record(
        &f,
        &[(
            ".docs-map",
            "src/lib.rs -> docs/a.md\nsrc/*.rs -> docs/b.md\n",
        )],
    );
    record(&f, &[("docs/a.md", "a"), ("docs/b.md", "b")]);
    record(&f, base);
    let base = git(&f.tree, &["rev-parse", "HEAD"]).unwrap();
    for path in removed {
        std::fs::remove_file(f.tree.join(path)).unwrap();
    }
    record(&f, head);
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let result = docs_map::check_on(&f.tree, &base, "HEAD", today);
    let report = crate::changelog_docs::check(&f.tree, &base, "HEAD", Some("2026-12-01")).unwrap();
    let asked = |text: &str| text.contains("src/lib.rs") || text.contains("src/part.rs");
    assert_eq!(
        result.as_ref().is_err_and(|error| asked(error)),
        report.docs_errors.iter().any(|error| asked(error)),
        "writer and range checks disagree: {result:?} {:?}",
        report.docs_errors
    );
    result
}

/// The listed module list, one declaration long.
const LIST: &str = "//! Parts.\npub mod old;\n";

#[test]
fn writer_docs_map_module_declarations_ask_for_no_document() {
    for added in [
        "mod new;",
        "pub mod new;",
        "pub(crate) mod new;",
        "pub(super) mod new;",
        "\nmod new;\n",
        "#[cfg(test)]\nmod new;",
        "#[cfg(all(unix, not(test)))]\n#[cfg(debug_assertions)]\npub mod new;",
        "mod café;",
    ] {
        let head = format!("//! Parts.\n{added}\npub mod old;\n");
        let result = module_list_check(
            &[("src/lib.rs", LIST), ("src/old.rs", "")],
            &[("src/lib.rs", &head), ("docs/b.md", "new part")],
            &[],
        );
        assert_eq!(result, Ok(()), "{added:?}");
    }
    // A new module beside a test-only one, as the change that was stopped in its merge run.
    let base = "#[cfg(test)]\n#[path = \"support.rs\"]\nmod support;\n\npub mod a;\npub mod c;\n";
    let head = base.replace(
        "pub mod c;",
        "pub mod b;\n#[cfg(target_os = \"linux\")]\nmod b2;\npub mod c;",
    );
    let result = module_list_check(
        &[("src/lib.rs", base)],
        &[
            ("src/lib.rs", &head),
            ("src/b.rs", "new"),
            ("docs/b.md", "the new part"),
        ],
        &[],
    );
    assert_eq!(result, Ok(()));
    // Brackets and quotes inside literals and comments hide nothing from a later declaration.
    let base = concat!(
        "const Q: char = '\"';\nconst R: &str = r#\"{\"#; // {\n/* ( /* [ */ */\n",
        "fn a<'a>(x: &'a str) -> &'a str { x }\n",
    );
    for (base, head) in [
        (base.to_owned(), format!("{base}mod new;\n")),
        ("#[cfg(test)]\nmod old;\n".into(), "mod old;\n".into()),
        // `path =` among another attribute's arguments redirects nothing.
        (
            "#[doc = stringify!({ let path = 1; })]\nmod old;\n".into(),
            "#[doc = stringify!({ let path = 1; })]\n#[cfg(unix)]\nmod old;\n".into(),
        ),
        // A condition named `path` redirects nothing.
        (
            "#[cfg(path)]\nmod old;\n".into(),
            "#[cfg(path)]\n#[cfg(unix)]\nmod old;\n".into(),
        ),
    ] {
        let result = module_list_check(
            &[("src/lib.rs", &base)],
            &[("src/lib.rs", &head), ("docs/b.md", "new part")],
            &[],
        );
        assert_eq!(result, Ok(()), "{head:?}");
    }
}

#[test]
fn writer_docs_map_declaration_that_is_no_top_level_code_is_content() {
    for (base, head, removed) in [
        (
            "const T: &str = \"\n\";\n",
            "const T: &str = \"\nmod new;\n\";\n",
            &[][..],
        ),
        (
            "const T: &str = r#\"\"\n\"#;\n",
            "const T: &str = r#\"\"\nmod new;\n\"#;\n",
            &[],
        ),
        (
            "const T: &str = \"a\nb\";\n",
            "const T: &str = \"a\n\nb\";\n",
            &[],
        ),
        ("/*!\n*/\n", "/*!\nmod new;\n*/\n", &[]),
        ("/* /* */\n*/\n", "/* /* */\nmod new;\n*/\n", &[]),
        ("mod outer {\n}\n", "mod outer {\nmod new;\n}\n", &[]),
        ("mod outer {\n}\n", "mod outer {\n\n}\n", &[]),
        (
            "#[path = \"other.rs\"]\n#[doc = stringify!({})]\nmod old;\n",
            "#[path = \"other.rs\"]\n#[doc = stringify!({})]\n#[cfg(unix)]\nmod old;\n",
            &[],
        ),
        (
            "#[cfg_attr(unix, path = \"other.rs\")]\nmod old;\n",
            "#[cfg_attr(unix, path = \"other.rs\")]\n#[cfg(unix)]\nmod old;\n",
            &[],
        ),
        (
            "#[path = \"other.rs\"]\nmod old;\n",
            "#[path = \"other.rs\"]\nmod new;\n",
            &["src/old.rs"],
        ),
        (
            "#[path = \"other.rs\"]\n#[cfg(unix)]\nmod old;\n",
            "#[path = \"other.rs\"]\nmod old;\n",
            &[],
        ),
    ] {
        let error = module_list_check(
            &[("src/lib.rs", base), ("src/old.rs", "old part\n")],
            &[("src/lib.rs", head), ("docs/b.md", "new part")],
            removed,
        );
        assert!(error.unwrap_err().contains("src/lib.rs"), "{head:?}");
    }
}

#[cfg(unix)]
#[test]
fn writer_docs_map_mode_change_beside_a_declaration_is_content() {
    let f = Fixture::new();
    record(&f, &[(".docs-map", "src/lib.rs -> docs/a.md\n")]);
    record(&f, &[("docs/a.md", "a"), ("src/lib.rs", LIST)]);
    let base = git(&f.tree, &["rev-parse", "HEAD"]).unwrap();
    let listed = "//! Parts.\nmod new;\npub mod old;\n";
    crate::executable_test_support::write_executable(f.tree.join("src/lib.rs"), listed);
    record(&f, &[]);
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let error = docs_map::check_on(&f.tree, &base, "HEAD", today).unwrap_err();
    assert!(error.contains("src/lib.rs -> docs/a.md"), "{error}");
}

#[test]
fn writer_docs_map_module_list_content_still_asks_for_its_document() {
    for added in [
        "#[path = \"other.rs\"]\nmod new;",
        "#[macro_use]\nmod new;",
        "mod new {}",
        "mod new {\n}",
        "/// The new part.\nmod new;",
        "// note\nmod new;",
        "mod new;\nconst LIMIT: u8 = 1;",
        "mod new;\nuse new::Part;",
        "mod new;\npub use new::Part;",
        "#[cfg(test)]\nfn helper() {}",
        "#[cfg(test)] #[macro_use]\nmod new;",
        "pub(in crate) mod new;",
        "mod new; // why",
    ] {
        let head = format!("//! Parts.\n{added}\npub mod old;\n");
        let error = module_list_check(
            &[("src/lib.rs", LIST), ("src/old.rs", "")],
            &[("src/lib.rs", &head), ("docs/b.md", "new part")],
            &[],
        )
        .unwrap_err();
        assert!(
            error.contains("src/lib.rs -> docs/a.md"),
            "{added:?}: {error}"
        );
    }
    // A cfg line taken from, or put above, something that is no declaration is content.
    for (base, head) in [
        ("#[cfg(test)]\nfn a() {}\n", "fn a() {}\n"),
        ("fn a() {}\n", "#[cfg(test)]\nfn a() {}\n"),
    ] {
        let error = module_list_check(&[("src/lib.rs", base)], &[("src/lib.rs", head)], &[]);
        assert!(error.unwrap_err().contains("src/lib.rs"), "{head:?}");
    }
}

#[test]
fn writer_docs_map_removed_module_declaration_needs_its_file_gone() {
    let base: &[(&str, &str)] = &[("src/lib.rs", LIST), ("src/old.rs", "old part\n")];
    let empty: &[(&str, &str)] = &[("src/lib.rs", "//! Parts.\n"), ("docs/b.md", "gone")];
    let kept = module_list_check(base, empty, &[]).unwrap_err();
    assert!(kept.contains("src/lib.rs -> docs/a.md"), "{kept}");
    assert_eq!(module_list_check(base, empty, &["src/old.rs"]), Ok(()));
    let renamed = [
        ("src/lib.rs", "//! Parts.\npub mod new;\n"),
        ("src/new.rs", "old part\n"),
        ("docs/b.md", "renamed"),
    ];
    assert_eq!(module_list_check(base, &renamed, &["src/old.rs"]), Ok(()));
    // The module of a plain file lives in the folder of that file's name.
    let nested: &[(&str, &str)] = &[
        ("src/lib.rs", LIST),
        ("src/part.rs", "mod inner;\n"),
        ("src/part/inner.rs", "x\n"),
        ("src/inner.rs", "sibling\n"),
    ];
    let without: &[(&str, &str)] = &[("src/part.rs", ""), ("docs/a.md", "x")];
    assert!(module_list_check(nested, without, &["src/inner.rs"])
        .unwrap_err()
        .contains("src/part.rs"));
    assert_eq!(
        module_list_check(nested, without, &["src/part/inner.rs"]),
        Ok(())
    );
}

#[test]
fn writer_docs_map_module_line_does_not_map_the_new_file() {
    let f = Fixture::new();
    let fragment = docs_map::fragment_path("src/lib.rs");
    record(
        &f,
        &[
            ("docs-map.d/policy", "# enforce-after: 2026-11-08\n"),
            ("docs-map.d/unmapped.json", "[]\n"),
            (&fragment, "src/lib.rs -> docs/a.md\n"),
            ("docs/a.md", "a"),
            ("src/lib.rs", "//! Parts.\n"),
        ],
    );
    let base = git(&f.tree, &["rev-parse", "HEAD"]).unwrap();
    record(
        &f,
        &[("src/lib.rs", "//! Parts.\nmod new;\n"), ("src/new.rs", "")],
    );
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let error = docs_map::check_on(&f.tree, &base, "HEAD", today).unwrap_err();
    assert!(error.contains("unmapped source: src/new.rs"), "{error}");
    assert!(!error.contains("docs/a.md"), "{error}");
}
