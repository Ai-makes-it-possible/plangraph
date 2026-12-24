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

#[test]
fn every_key_of_a_listed_repository_file_is_named_in_the_list() {
    let mut missing = Vec::new();
    for source in listed().source {
        if source.format == super::super::list::Format::Agents || source.no_example {
            continue;
        }
        let text = std::fs::read_to_string(repository().join(&source.file))
            .unwrap_or_else(|error| panic!("{}: {error}", source.file));
        // An example file names its keys also where it has them commented out.
        for leaf in read::leaves(&source, &text, true).unwrap_or_else(|| panic!("{}", source.file))
        {
            if source.entry(&leaf.key).is_none() {
                missing.push(format!("{}: {}", source.file, leaf.key.join(".")));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "keys the list does not name: {missing:#?}"
    );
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
