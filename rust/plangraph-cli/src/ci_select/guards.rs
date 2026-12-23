//! Pin tree-wide pytest execution to a committed CI candidate.
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

use pg_worker_core::{
    git::git,
    host_command,
    test_postgres::{self, Fixture},
};
use quick_xml::{events::Event, Reader};
use serde::{Deserialize, Serialize};

use super::{args::Args, selection};

const CORE: [&str; 4] = [
    "tests/test_spawner_utf8.py::test_spawner_ast",
    "tests/test_check_file_size.py::test_malformed_batch_header_refuses",
    "tests/test_check_new_code_lang.py::test_rust_crate_passes",
    "tests/test_check_changelog_docs.py::test_code_change_without_changelog_fails",
];
const IMPORT: [&str; 2] = [
    "tests/test_spawner_import_guard.py::test_rust_python_has_no_test_dependencies",
    "tests/test_spawner_import_guard.py::test_no_bare_python_subprocesses",
];
const EXAMPLES: &str = "tests/test_split_examples.py::test_generated_files_are_up_to_date";
const LIMIT: u64 = 1024 * 1024;

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    base: String,
    head: String,
    expected: Vec<String>,
    observed: BTreeMap<String, String>,
    status: i32,
}

/// The PR uses the event diff, while a full queue candidate always needs guards.
pub(super) fn mode(
    root: &Path,
    event: &str,
    base: &str,
    head: &str,
    affected: bool,
) -> &'static str {
    if event == "merge_group" {
        return "required";
    }
    if event != "pull_request" || !affected {
        return "off";
    }
    match selection::committed_paths(root, event, base, head) {
        Ok(paths) if !paths.is_empty() && paths.iter().all(|path| selection::is_text(path)) => {
            "text-only"
        }
        _ => "required",
    }
}

/// Require the requested object to be the actual checkout and derive the independent inventory.
fn expected(root: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    let paths = selection::committed_paths(root, "merge_group", base, head)?;
    if git(
        root,
        &["--no-replace-objects", "rev-parse", "--verify", "HEAD"],
    )
    .map_err(|error| error.to_string())?
        != head
    {
        return Err(format!(
            "tree guards: checkout differs from requested head {head}"
        ));
    }
    let imports = paths.iter().any(|path| {
        (path.starts_with("rust/") && path.ends_with(".rs"))
            || (path.starts_with("tests/") && path.ends_with(".py"))
    });
    let examples = paths.iter().any(|path| selection::example_input(path));
    Ok(CORE
        .into_iter()
        .chain(IMPORT.into_iter().filter(|_| imports))
        .chain(examples.then_some(EXAMPLES))
        .map(str::to_owned)
        .collect())
}

/// Give the examples test the database its generator imports into; without one the run fails.
fn database(command: &mut Command) -> Result<Option<Fixture>, String> {
    test_postgres::sanitize(command);
    command.env_remove("PG_SCHEMA");
    if let Some(dsn) = test_postgres::authorized_dsn() {
        command.env("PG_DSN", dsn);
        return Ok(None);
    }
    let tools = test_postgres::tools(&std::env::var_os("PATH").unwrap_or_default())
        .ok_or_else(|| {
            format!("tree guards: {EXAMPLES} needs PostgreSQL server tools (set PG_BIN) or PLANGRAPH_TEST_PG_DSN")
        })?;
    let deadline = Instant::now() + Duration::from_secs(120);
    let fixture = Fixture::start(&tools, deadline, |tool| Command::new(tool))
        .map_err(|error| format!("tree guards: PostgreSQL fixture: {error}"))?;
    command.env("PG_DSN", fixture.dsn());
    Ok(Some(fixture))
}

/// Read only bounded reports and receipts.
fn bounded(path: &Path) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut data))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if data.len() as u64 > LIMIT {
        return Err(format!(
            "{}: tree guard evidence exceeds {LIMIT} bytes",
            path.display()
        ));
    }
    Ok(data)
}

/// Match pytest's xUnit module, class, and case against exact expected identities.
fn xunit(id: &str) -> (String, &str) {
    let (path, qualified) = id.split_once("::").expect("guard node ID");
    let mut module = path.trim_end_matches(".py").replace('/', ".");
    let name = if let Some((class, name)) = qualified.rsplit_once("::") {
        module.push('.');
        module.push_str(&class.replace("::", "."));
        name
    } else {
        qualified
    };
    (module, name)
}

/// Require each JUnit row to represent one completed passing call.
fn observed(data: &[u8], expected: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut reader = Reader::from_reader(data);
    reader.config_mut().trim_text(true);
    let mut nesting: Vec<Vec<u8>> = Vec::new();
    let mut cases = BTreeMap::new();
    let mut roots = 0;
    loop {
        match reader.read_event().map_err(|error| error.to_string())? {
            event @ (Event::Start(_) | Event::Empty(_)) => {
                let (tag, empty) = match event {
                    Event::Start(tag) => (tag, false),
                    Event::Empty(tag) => (tag, true),
                    _ => unreachable!(),
                };
                let name = tag.name();
                match (nesting.last().map(Vec::as_slice), name.as_ref()) {
                    (None, b"testsuites") if roots == 0 => roots += 1,
                    (Some(b"testsuites"), b"testsuite") => {}
                    (Some(b"testsuite"), b"testcase") => {
                        let mut identity = (None, None);
                        for field in tag.attributes() {
                            let field = field.map_err(|error| error.to_string())?;
                            let value = || {
                                field
                                    .decode_and_unescape_value(reader.decoder())
                                    .map(|value| value.into_owned())
                                    .map_err(|error| error.to_string())
                            };
                            match field.key.as_ref() {
                                b"classname" => identity.0 = Some(value()?),
                                b"name" => identity.1 = Some(value()?),
                                _ => {}
                            }
                        }
                        let id = expected
                            .iter()
                            .find(|id| {
                                let (class, name) = xunit(id);
                                identity.0.as_deref() == Some(class.as_str())
                                    && identity.1.as_deref() == Some(name)
                            })
                            .ok_or_else(|| format!("unexpected tree guard row {identity:?}"))?;
                        if cases.insert(id.clone(), "passed".into()).is_some() {
                            return Err(format!("duplicate tree guard: {id}"));
                        }
                    }
                    (Some(b"testcase"), b"system-out" | b"system-err") => {}
                    _ => {
                        return Err(format!(
                            "unexpected or failed tree guard report: {}",
                            String::from_utf8_lossy(name.as_ref())
                        ))
                    }
                }
                if !empty {
                    nesting.push(name.as_ref().to_vec());
                }
            }
            Event::End(_) if nesting.pop().is_some() => {}
            Event::Decl(_) if roots == 0 => {}
            Event::Text(text)
                if text.is_empty()
                    || nesting.last().is_some_and(|name| {
                        matches!(name.as_slice(), b"system-out" | b"system-err")
                    }) => {}
            Event::Eof if roots == 1 && nesting.is_empty() => break,
            _ => return Err("malformed or nonexecuted tree guard report".into()),
        }
    }
    for id in expected {
        if !cases.contains_key(id) {
            return Err(format!("missing tree guard: {id}"));
        }
    }
    Ok(cases)
}

/// Run the exact guard set using a fresh report and publish one passing receipt.
fn run(root: &Path, python: &str, receipt: &Path, mut record: Receipt) -> Result<(), String> {
    if receipt.try_exists().map_err(|error| error.to_string())? {
        return Err(format!(
            "tree guard receipt already exists: {}",
            receipt.display()
        ));
    }
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let report = dir.path().join("report.xml");
    let mut command = Command::new(python);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("PYTEST_SHARD") {
            command.env_remove(name);
        }
    }
    command
        .current_dir(root)
        .env_remove("PYTEST_ADDOPTS")
        .env_remove("PYTEST_PLUGINS")
        .env("PYTEST_DISABLE_PLUGIN_AUTOLOAD", "1")
        .args([
            "-m",
            "pytest",
            "-o",
            "addopts=",
            "-o",
            "junit_family=xunit2",
        ])
        .arg(format!("--junitxml={}", report.display()))
        .args(&record.expected);
    let _database = if record.expected.iter().any(|id| id == EXAMPLES) {
        database(&mut command)?
    } else {
        None
    };
    let output = host_command::capture(&mut command, Duration::from_secs(300))
        .map_err(|error| format!("tree guards at {} failed: {error}", record.head))?;
    print!("{}", String::from_utf8_lossy(&output.stdout));
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    if !output.status.success() {
        return Err(format!(
            "tree guards at {} failed: {}",
            record.head, output.status
        ));
    }
    record.observed = observed(&bounded(&report)?, &record.expected)?;
    let bytes = serde_json::to_vec(&record).map_err(|error| error.to_string())?;
    let parent = receipt
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    std::io::Write::write_all(&mut file, &bytes).map_err(|error| error.to_string())?;
    file.persist_noclobber(receipt)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Print guard IDs, run and observe them, or verify the receipt against the current checkout.
pub(super) fn command(root: &Path, command: &str, argv: &[String]) -> Result<(), String> {
    let switches = if command == "tree-guard-ids" {
        &["deselect-options"][..]
    } else {
        &[]
    };
    let args = Args::parse(argv, switches, &["base", "head", "python", "receipt"])?;
    let base = args.required("base")?;
    let head = args.required("head")?;
    let expected = expected(root, base, head)?;
    if command == "tree-guard-ids" {
        if args.has("deselect-options") {
            let safe = prefix_safe_ids(root, expected)?;
            println!("{}", deselect_options(&safe));
        } else {
            println!("{}", expected.join("\n"));
        }
        return Ok(());
    }
    let receipt = Path::new(args.required("receipt")?);
    let mut record = Receipt {
        version: 1,
        base: base.into(),
        head: head.into(),
        expected,
        observed: BTreeMap::new(),
        status: 0,
    };
    if command == "run-tree-guards" {
        return run(root, args.required("python")?, receipt, record);
    }
    let published: Receipt =
        serde_json::from_slice(&bounded(receipt)?).map_err(|error| error.to_string())?;
    record.observed = record
        .expected
        .iter()
        .map(|id| (id.clone(), "passed".into()))
        .collect();
    if published != record {
        return Err(format!(
            "tree guard receipt does not prove execution for {head} against {base}"
        ));
    }
    println!(
        "tree guards: {} passed for {head} against {base}",
        record.expected.len()
    );
    Ok(())
}

/// Pytest uses a prefix match, so leave both tests in the ordinary run on a collision.
fn prefix_safe_ids(root: &Path, guards: Vec<String>) -> Result<Vec<String>, String> {
    let mut safe = Vec::new();
    for id in guards {
        let (file, qualified) = id.split_once("::").ok_or("invalid guard ID")?;
        let name = qualified.rsplit("::").next().ok_or("missing guard name")?;
        let source = std::fs::read_to_string(root.join(file))
            .map_err(|error| format!("tree guards: {file}: {error}"))?;
        let sibling = regex::Regex::new(&format!(r"\b{}\w+", regex::escape(name)))
            .map_err(|error| error.to_string())?;
        if !sibling.is_match(&source) {
            safe.push(id);
        }
    }
    Ok(safe)
}

/// Encode every exact node ID as one argument for pytest's shlex reader.
fn deselect_options(ids: &[String]) -> String {
    ids.iter()
        .map(|id| format!("--deselect='{}'", id.replace('\'', "'\"'\"'")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Preserve brackets, spaces and literal quotes in pytest option values.
#[test]
fn tree_guard_deselect_options_keep_literal_node_ids() {
    let ids = [
        "tests/test_example.py::test_value[case with spaces]".into(),
        "tests/test_example.py::test_value[it's \"quoted\" \\ input]".into(),
    ];
    assert_eq!(
        deselect_options(&ids),
        r#"--deselect='tests/test_example.py::test_value[case with spaces]' --deselect='tests/test_example.py::test_value[it'"'"'s "quoted" \ input]'"#
    );
}

/// Bounded JUnit evidence must contain exactly the completed call reports.
#[test]
fn tree_guard_rejects_nonexecuted_duplicate_failed_and_wrong_head() {
    let expected = [CORE[0].to_owned()];
    let row = r#"<testcase classname="tests.test_spawner_utf8" name="test_spawner_ast"/>"#;
    for (body, pass) in [
        (row.to_owned(), true),
        (String::new(), false),
        (row.repeat(2), false),
        (
            row.replace("test_spawner_ast", "test_spawner_ast_other"),
            false,
        ),
        (row.replace("/>", "><skipped/></testcase>"), false),
        (row.replace("/>", "><failure/></testcase>"), false),
        (row.replace("/>", "><error/></testcase>"), false),
    ] {
        let xml = format!("<testsuites><testsuite>{body}</testsuite></testsuites>");
        assert_eq!(observed(xml.as_bytes(), &expected).is_ok(), pass, "{xml}");
    }
    assert!(observed(b"<testsuites><testsuite>", &expected).is_err());
}
