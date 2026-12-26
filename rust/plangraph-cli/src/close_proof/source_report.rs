//! Read nextest's passing test rows from the exact green workflow run.
use super::{
    source::{queue_run, Source},
    NamedTest,
};
use crate::ci_watch::github::{self, Gh, Github};
use quick_xml::{events::Event, Reader};
use std::{fs, time::Instant};

pub(super) struct Reports(Option<tempfile::TempDir>);

impl Reports {
    /// One attempt has one set of named artifacts. Leave a rerun unclear without attempt binding.
    pub fn download(repository: &str, run: u64, deadline: Instant) -> Self {
        let dir = (|| {
            let mut gh = Gh {
                repo: repository.into(),
            };
            let run_json =
                github::bounded(deadline.saturating_duration_since(Instant::now()), || {
                    gh.value(&format!("actions/runs/{run}"))
                })
                .ok()?;
            if run_json["run_attempt"] != 1
                || run_json["id"].as_u64() != Some(run)
                || !queue_run(&run_json)
            {
                return None;
            }
            let dir = tempfile::tempdir().ok()?;
            github::bounded(deadline.saturating_duration_since(Instant::now()), || {
                github::command(
                    "gh",
                    &[
                        "run",
                        "download",
                        &run.to_string(),
                        "--repo",
                        repository,
                        "--pattern",
                        "rust-junit-shard-*",
                        "--dir",
                        dir.path().to_str().unwrap_or_default(),
                    ],
                )
            })
            .ok()?;
            Some(dir)
        })();
        Self(dir)
    }

    /// Match the case in its Cargo binary's suite.
    pub fn passed(&self, source: &Source<'_>, merge: &str, test: &NamedTest) -> bool {
        let Some(dir) = &self.0 else { return false };
        let Some((suite, case)) = rust_case(source, merge, test) else {
            return false;
        };
        (1..=3).any(|shard| {
            let xml = dir
                .path()
                .join(format!("rust-junit-shard-{shard}/junit.xml"));
            if !xml
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() <= 16 << 20)
            {
                return false;
            }
            fs::read(xml).is_ok_and(|bytes| passed(&bytes, &suite, &case))
        })
    }
}

/// Resolve the Cargo binary's nextest ID and the case within it.
fn rust_case(source: &Source<'_>, merge: &str, test: &NamedTest) -> Option<(String, String)> {
    if !test.file.ends_with(".rs") {
        return None;
    }
    let (root, file, integration) = if let Some((root, file)) = cargo_source(&test.file, "tests") {
        (root, file, true)
    } else {
        let (root, file) = cargo_source(&test.file, "src")?;
        (root, file, false)
    };
    let manifest = source
        .git(&["show", &format!("{merge}:{root}Cargo.toml")])
        .ok()?;
    let manifest: toml::Value = toml::from_str(&manifest).ok()?;
    let package = manifest.get("package")?.get("name")?.as_str()?;
    if integration {
        let (target, module) = target_path(file);
        return Some((
            format!("{package}::{target}"),
            case_name(module, &test.name),
        ));
    }
    let src = format!("src/{file}");
    if let Some(bin) = manifest
        .get("bin")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .find(|bin| bin.get("path").and_then(toml::Value::as_str) == Some(&src))
    {
        return Some((
            format!("{package}::bin/{}", bin.get("name")?.as_str()?),
            test.name.clone(),
        ));
    }
    if file == "main.rs" {
        return Some((format!("{package}::bin/{package}"), test.name.clone()));
    }
    if let Some(file) = file.strip_prefix("bin/") {
        let (target, module) = target_path(file);
        return Some((
            format!("{package}::bin/{target}"),
            case_name(module, &test.name),
        ));
    }
    let module = file.trim_end_matches(".rs").trim_end_matches("/mod");
    Some((
        package.into(),
        case_name(if module == "lib" { "" } else { module }, &test.name),
    ))
}

/// Find the crate path, including crates rooted at the repository root.
fn cargo_source<'a>(file: &'a str, directory: &str) -> Option<(&'a str, &'a str)> {
    let prefix = format!("{directory}/");
    if let Some(file) = file.strip_prefix(&prefix) {
        return Some(("", file));
    }
    let index = file.rfind(&format!("/{prefix}"))? + 1;
    Some((&file[..index], &file[index + prefix.len()..]))
}

/// Split the name of a conventional Cargo target from a source path inside it.
fn target_path(file: &str) -> (&str, &str) {
    let path = file.trim_end_matches(".rs");
    let (target, module) = path.split_once('/').unwrap_or((path, ""));
    (
        target,
        if module == "main" {
            ""
        } else {
            module.trim_end_matches("/mod")
        },
    )
}

/// A bare case in a conventional module path has that module's qualifier in nextest.
fn case_name(module: &str, declared: &str) -> String {
    if module.is_empty() || declared.contains("::") {
        declared.to_owned()
    } else {
        format!("{}::{declared}", module.replace('/', "::"))
    }
}

/// A failure, skipped case or retry failure is never interpreted as a passing row.
fn passed(bytes: &[u8], wanted_suite: &str, wanted_case: &str) -> bool {
    let mut reader = Reader::from_reader(bytes);
    let mut suites = Vec::new();
    let mut case = None;
    let mut result = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) if element.name().as_ref() == b"testsuite" => {
                let name = element
                    .try_get_attribute("name")
                    .ok()
                    .flatten()
                    .and_then(|a| {
                        a.decode_and_unescape_value(reader.decoder())
                            .ok()
                            .map(|v| v.into_owned())
                    });
                suites.push(name.is_some_and(|name| name == wanted_suite));
            }
            Ok(Event::End(element)) if element.name().as_ref() == b"testsuite" => {
                suites.pop();
            }
            Ok(event @ (Event::Start(_) | Event::Empty(_))) => {
                let (element, empty) = match event {
                    Event::Start(e) => (e, false),
                    Event::Empty(e) => (e, true),
                    _ => unreachable!(),
                };
                match element.name().as_ref() {
                    b"testcase" if suites.last() == Some(&true) => {
                        let matches = element
                            .try_get_attribute("name")
                            .ok()
                            .flatten()
                            .and_then(|a| {
                                a.decode_and_unescape_value(reader.decoder())
                                    .ok()
                                    .map(|v| v.into_owned())
                            })
                            .is_some_and(|name| name == wanted_case);
                        if empty {
                            result |= matches;
                        } else {
                            case = Some(matches);
                        }
                    }
                    b"failure" | b"error" | b"skipped" | b"rerunFailure" | b"flakyFailure"
                        if case.is_some() =>
                    {
                        case = Some(false)
                    }
                    _ => {}
                }
            }
            Ok(Event::End(element)) if element.name().as_ref() == b"testcase" => {
                result |= case.take() == Some(true);
            }
            Ok(Event::Eof) => return result && suites.is_empty() && case.is_none(),
            Err(_) => return false,
            _ => {}
        }
    }
}

#[test]
fn a_report_proves_only_the_exact_passing_test() {
    let xml = br#"<testsuites><testsuite name="crate::target">
        <testcase name="pass"/><testcase name="did_not_run"><skipped/></testcase>
        <testcase name="bad"><failure/></testcase>
        </testsuite></testsuites>"#;
    assert!(passed(xml, "crate::target", "pass"));
    assert!(!passed(xml, "crate::other", "pass"));
    assert!(!passed(xml, "crate::target", "bad"));
    assert!(!passed(xml, "crate::target", "did_not_run"));
}
