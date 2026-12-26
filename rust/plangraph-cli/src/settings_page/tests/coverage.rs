//! The repository's own list against the repository's own files.
use super::super::{list::List, read};
use std::path::{Path, PathBuf};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn listed() -> List {
    List::load(&repository())
        .expect("the list parses")
        .expect("the repository has a list")
}

/// Check the real file readers against repository examples and complete typed specimens.
fn missing_keys(list: List) -> Vec<String> {
    let mut missing = Vec::new();
    for source in list.source {
        if source.format == super::super::list::Format::Agents {
            continue;
        }
        let text = if source.no_example {
            assert_eq!(
                source.file, "feeder-live.toml",
                "supply an example or a typed specimen"
            );
            crate::feeder::live::complete_live_setting()
        } else {
            let file = source.example.as_deref().unwrap_or(&source.file);
            std::fs::read_to_string(repository().join(file))
                .unwrap_or_else(|error| panic!("{file}: {error}"))
        };
        // Environment examples also name the keys they comment out.
        missing.extend(
            read::leaves(&source, &text, true)
                .unwrap_or_else(|| panic!("{}", source.file))
                .into_iter()
                .filter(|leaf| source.entry(&leaf.key).is_none())
                .map(|leaf| format!("{}: {}", source.file, leaf.key.join("."))),
        );
    }
    missing
}

/// Every source with configuration fields must account for those fields in the catalogue.
#[test]
fn every_key_of_a_listed_source_is_named_in_the_list() {
    let missing = missing_keys(listed());
    assert!(
        missing.is_empty(),
        "keys the list does not name: {missing:#?}"
    );
}

/// The coverage check catches missing fields even for an installed-only source.
#[test]
fn coverage_catches_an_omitted_feeder_live_field() {
    let mut list = listed();
    list.source
        .retain(|source| source.file == "feeder-live.toml" && source.no_example);
    let [source] = list.source.as_mut_slice() else {
        panic!("the feeder live policy has no checked-in file");
    };
    source.setting.retain(|entry| entry.key != "writers");
    assert_eq!(missing_keys(list), ["feeder-live.toml: writers"]);
}

#[test]
fn every_entry_says_what_it_is() {
    for source in listed().source {
        for entry in &source.setting {
            let named = entry.name.is_some() && entry.subject.is_some();
            assert!(
                named != entry.not_a_setting.is_some(),
                "{}: {}",
                source.file,
                entry.key
            );
            assert!(!entry.key.is_empty());
        }
    }
}

/// Code, documents and unit files; every other file there holds, or may hold, settings.
const NOT_SETTINGS: [&str; 11] = [
    "gitignore",
    "in",
    "md",
    "mjs",
    "patch",
    "ps1",
    "psm1",
    "py",
    "service",
    "sh",
    "timer",
];

fn files(folder: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, found);
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy();
        let kind = name.rsplit('.').next().unwrap();
        if !NOT_SETTINGS.contains(&kind) && kind != "socket" {
            let relative = path.strip_prefix(repository()).unwrap();
            found.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[test]
fn every_configuration_policy_and_limits_file_is_listed_or_excluded() {
    // The site file is named by the item and lies outside the three folders.
    let mut found = vec!["examples/site.toml.example".to_owned()];
    for folder in ["configuration", "deploy", "catalog"] {
        files(&repository().join(folder), &mut found);
    }
    let list = listed();
    let missing: Vec<&String> = found
        .iter()
        .filter(|name| {
            let listed = list.source.iter().any(|source| source.file == **name);
            let excluded = list.excluded.iter().any(|row| {
                **name == row.path || (row.path.ends_with('/') && name.starts_with(&row.path))
            });
            listed == excluded
        })
        .collect();
    assert!(
        missing.is_empty(),
        "list each as a source or exclude it with a reason: {missing:#?}"
    );
}
