//! Turn failed jobs into bounded, platform-specific replay commands.

use super::{Platform, Red, Replayed};
use crate::ci_watch::{github::Github, logs, train_reds};
use crate::fast_checks::red::{cargo_target, RustFailures};
use pg_worker_core::host_command::capture;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::Path,
    process::{Command, Output},
    sync::LazyLock,
    time::Duration,
};

const BUDGET: Duration = Duration::from_secs(900);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum Check {
    Pytest(String),
    Rust(String),
    Cargo(Vec<String>),
}

const HINT: &str = "error: test failed, to rerun pass";

type Checks = BTreeSet<Check>;
type Evidence<T> = Result<T, &'static str>;

/// Separate an Actions timestamp while retaining the indentation of the runner's record.
fn timestamped(line: &str) -> Option<&str> {
    let (stamp, text) = line.split_once(' ')?;
    (stamp.as_bytes().get(10) == Some(&b'T')
        && stamp.ends_with('Z')
        && stamp.starts_with(|c: char| c.is_ascii_digit()))
    .then_some(text)
}

/// Recognize the forge's job, step and timestamp fields before interpreting the message.
fn forge_line(line: &str) -> Option<(&str, &str, &str)> {
    let mut fields = line.splitn(3, '\t');
    let job = fields.next()?;
    let step = fields.next()?;
    let text = timestamped(fields.next()?)?;
    Some((job, step, text))
}

/// Scope a raw full log if it consists of one complete, explicitly named Actions group.
fn full_group<'a>(log: &'a str, step: &str) -> Option<Vec<&'a str>> {
    let mut lines = log.lines().map(timestamped);
    if lines.next()??.strip_prefix("##[group]")? != step || lines.next_back()?? != "##[endgroup]" {
        return None;
    }
    let lines: Vec<_> = lines.collect::<Option<_>>()?;
    (lines.iter().all(|line| !line.starts_with("##["))
        && lines.iter().any(|line| !line.trim().is_empty()))
    .then_some(lines)
}

/// Require one contiguous failed step, and reject unknown labels or mixed fallback responses.
fn attributed<'a>(
    log: &'a str,
    name: &str,
    step: &str,
    steps: &[Value],
    fallback: bool,
) -> Evidence<Vec<&'a str>> {
    if !log.ends_with('\n') || log.contains("[log truncated") || log.contains('\u{fffd}') {
        return Err("incomplete job log");
    }
    if let Some(lines) = (!fallback).then(|| full_group(log, step)).flatten() {
        return Ok(lines);
    }
    let mut selected = Vec::new();
    let mut left_step = false;
    for line in log.lines() {
        let (job, label, text) = forge_line(line).ok_or("log has unscoped records")?;
        if job != name
            || (fallback && label != step)
            || !steps.iter().any(|row| row["name"] == label)
        {
            return Err("log mixes job or step identities");
        }
        if label == step {
            if left_step {
                return Err("log repeats the failed-step boundary");
            }
            selected.push(text);
        } else {
            left_step |= !selected.is_empty();
        }
    }
    if selected.iter().all(|line| line.trim().is_empty()) {
        return Err("failed-step log is empty");
    }
    Ok(selected)
}

/// Retrieve exact failed-step evidence, retrying attribution through the pinned attempt endpoint.
fn failed_log(
    gh: &mut impl Github,
    red: &Red,
    id: u64,
    name: &str,
    step: &str,
    job: &Value,
) -> Evidence<Checks> {
    let steps = job["steps"].as_array().ok_or("missing step metadata")?;
    if let Ok(log) = gh.log(id) {
        if let Ok(lines) = attributed(&log, name, step, steps, false) {
            return named(&lines.join("\n"));
        }
    }
    let log = gh
        .failed_log(red.run, red.attempt, id)
        .map_err(|_| "pinned failed-step log unavailable")?;
    named(&attributed(&log, name, step, steps, true)?.join("\n"))
}

/// Remove terminal colors without collapsing whitespace or runner framing.
fn plain(text: &str) -> std::borrow::Cow<'_, str> {
    static ANSI: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").unwrap());
    ANSI.replace_all(text, "")
}

/// Validate the whole Cargo argument list before using the shared target decoder.
fn target(line: &str) -> Evidence<String> {
    let args = line
        .trim()
        .strip_prefix(&format!("{HINT} "))
        .unwrap_or(line.trim())
        .strip_prefix('`')
        .and_then(|args| args.strip_suffix('`'))
        .ok_or("invalid Cargo rerun hint")?;
    let mut words = args.split_ascii_whitespace();
    let mut package = false;
    let mut choice = false;
    while let Some(flag) = words.next() {
        match flag {
            "-p" | "--package" if !package => {
                words
                    .next()
                    .filter(|arg| !arg.starts_with('-'))
                    .ok_or("missing Cargo package")?;
                package = true;
            }
            "--lib" | "--test" | "--bin" if !choice => {
                if flag != "--lib" {
                    words
                        .next()
                        .filter(|arg| !arg.starts_with('-'))
                        .ok_or("missing Cargo target")?;
                }
                choice = true;
            }
            _ => return Err("invalid or repeated Cargo rerun argument"),
        }
    }
    if !package || !choice {
        return Err("Cargo rerun hint needs one package and one target");
    }
    let decoded = cargo_target(line).ok_or("invalid Cargo target")?;
    if train_reds::rust_case(&format!("{} case", binary_id(&decoded))).is_none() {
        return Err("invalid Cargo target selector");
    }
    Ok(decoded)
}

/// Convert the shared Cargo target representation to the nextest binary identity.
fn binary_id(target: &str) -> String {
    target.strip_suffix("/lib").map_or_else(
        || target.replace("/test/", "::").replace("/bin/", "::bin/"),
        str::to_owned,
    )
}

/// A Cargo Running record supplies the binary and sometimes the package as a build path.
struct Running<'a> {
    source: &'a str,
    exe: &'a str,
}

impl<'a> Running<'a> {
    /// Parse Cargo's source and executable fields without using a source filename as identity.
    fn parse(line: &'a str) -> Evidence<Self> {
        let (source, exe) = line
            .rsplit_once(" (")
            .and_then(|(source, exe)| Some((source, exe.strip_suffix(')')?)))
            .ok_or("invalid Cargo Running record")?;
        Ok(Self {
            source: source.strip_prefix("unittests ").unwrap_or(source),
            exe,
        })
    }

    /// Compare each identity that the Running record supplies with the validated rerun hint.
    fn matches(&self, target: &str) -> bool {
        let (package, choice) = target.split_once('/').expect("decoded Cargo target");
        let exe = self.exe.rsplit(['/', '\\']).next().unwrap_or_default();
        let exe = exe.strip_suffix(".exe").unwrap_or(exe);
        let Some(stem) = without_build_hash(exe) else {
            return false;
        };
        let path = format!("/{}", self.source.replace('\\', "/"));
        let kind = match path.rsplit_once("/src/").map(|(_, source)| source) {
            Some("lib.rs") => Some("lib"),
            Some(source) if source == "main.rs" || source.starts_with("bin/") => Some("bin"),
            _ if path.contains("/tests/") => Some("test"),
            _ => None,
        };
        let (choice, expected) = choice.split_once('/').unwrap_or((choice, package));
        let exe_path = self.exe.replace('\\', "/");
        let build_package = exe_path.rsplit_once("/build/").and_then(|(_, rest)| {
            let (name, rest) = rest.split_once('/')?;
            rest.split('/').any(|part| part == "out").then_some(name)
        });
        (stem == expected || (choice == "lib" && stem == expected.replace('-', "_")))
            && kind.is_none_or(|kind| kind == choice)
            && build_package
                .is_none_or(|found| found == package || without_build_hash(found) == Some(package))
    }
}

/// Separate the executable name from its hexadecimal Cargo build hash.
fn without_build_hash(name: &str) -> Option<&str> {
    let (stem, hash) = name.rsplit_once('-')?;
    (!hash.is_empty() && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(stem)
}

#[derive(Default)]
struct CargoGroup<'a> {
    running: Option<Running<'a>>,
    started: bool,
    succeeded: bool,
    observed: RustFailures,
    pending: BTreeSet<&'a str>,
    complete: Option<BTreeSet<String>>,
    hint: Option<String>,
}

impl<'a> CargoGroup<'a> {
    /// Process the runner's failed case, summary or hint within a single binary.
    fn observe(&mut self, line: &'a str) -> Evidence<bool> {
        if line.trim_start().starts_with(HINT) {
            if self.hint.is_some() || (self.complete.is_none() && self.running.is_none()) {
                return Err("duplicate or unbound Cargo rerun hint");
            }
            self.hint = Some(target(line)?);
        } else if let Some(case) = libtest_failure(line) {
            if self.complete.is_some() || self.succeeded || !self.pending.insert(case) {
                return Err("duplicate or nested libtest failure");
            }
            self.observed.observe(line);
        } else if line.starts_with("test result: FAILED") {
            self.observed.observe(line);
            let group = self
                .observed
                .groups
                .pop()
                .ok_or("invalid libtest summary")?;
            let count = libtest_count(line).ok_or("invalid libtest failure count")?;
            if self.complete.is_some()
                || self.succeeded
                || count == 0
                || count != self.pending.len()
                || count != group.len()
            {
                return Err("libtest failure count does not match its cases");
            }
            self.pending.clear();
            self.complete = Some(group.into_iter().collect());
        } else if line.starts_with("test result: ok.") {
            if self.has_failure() || self.succeeded {
                return Err("unexpected libtest success summary");
            }
            self.succeeded = true;
        } else if line.starts_with("test result: ") {
            return Err("invalid libtest summary");
        } else if libtest_start(line) {
            if self.started || self.succeeded || self.complete.is_some() || !self.pending.is_empty()
            {
                return Err("nested libtest invocation");
            }
            self.started = true;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    /// Whether this scope contains failure evidence that has to be resolved.
    fn has_failure(&self) -> bool {
        self.hint.is_some() || !self.pending.is_empty() || self.complete.is_some()
    }

    /// Bind a completed group to its unique hint and discard that binary's local observations.
    fn finish(&mut self, paired: &mut BTreeSet<String>, checks: &mut Checks) -> Evidence<()> {
        let group = std::mem::take(self);
        if !group.has_failure() {
            if (group.running.is_some() || group.started) && !group.succeeded {
                return Err("Cargo Running target has no result");
            }
            return Ok(());
        }
        let (Some(target), Some(cases)) = (group.hint, group.complete) else {
            return Err("incomplete Cargo failure group");
        };
        if group
            .running
            .is_some_and(|running| !running.matches(&target))
        {
            return Err("Cargo rerun hint differs from the Running target");
        }
        let binary = binary_id(&target);
        if !paired.insert(target) {
            return Err("duplicate Cargo binary in an invocation");
        }
        for case in cases {
            let selector = format!("{binary} {case}");
            train_reds::rust_case(&selector).ok_or("invalid libtest selector")?;
            checks.insert(Check::Rust(selector));
        }
        Ok(())
    }
}

/// Interpret only libtest's unindented runner records as failed case names.
fn libtest_failure(line: &str) -> Option<&str> {
    line.strip_prefix("test ")?.strip_suffix(" ... FAILED")
}

/// Identify libtest's own invocation header.
fn libtest_start(line: &str) -> bool {
    line.strip_prefix("running ")
        .and_then(|rest| rest.split_once(' '))
        .is_some_and(|(count, unit)| {
            count.parse::<usize>().is_ok() && matches!(unit, "test" | "tests")
        })
}

/// Parse the failure count in the parent libtest summary.
fn libtest_count(line: &str) -> Option<usize> {
    let (passed, rest) = line
        .strip_prefix("test result: FAILED. ")?
        .split_once(" passed; ")?;
    passed.parse::<usize>().ok()?;
    let (count, suffix) = rest.split_once(" failed")?;
    if !suffix.is_empty() && !suffix.starts_with(';') {
        return None;
    }
    count.parse().ok()
}

/// Skip a libtest diagnostic block only when its parent case list and summary are identifiable.
fn libtest_diagnostics(lines: &[&str], pending: &BTreeSet<&str>) -> Evidence<usize> {
    let header = |line: &str| {
        line.strip_prefix("---- ")
            .and_then(|name| {
                name.strip_suffix(" stdout ----")
                    .or_else(|| name.strip_suffix(" stderr ----"))
            })
            .is_some_and(|name| pending.contains(name))
    };
    let first = lines
        .iter()
        .position(|line| !line.trim().is_empty())
        .ok_or("libtest diagnostics have no parent summary")?;
    // The outer runner emits an exact, indented case list before its summary.
    let list_end = |start: usize| {
        let mut names = BTreeSet::new();
        let mut index = start;
        while let Some(name) = lines.get(index).and_then(|line| line.strip_prefix("    ")) {
            if !pending.contains(name) || !names.insert(name) {
                return None;
            }
            index += 1;
        }
        while lines.get(index) == Some(&"") {
            index += 1;
        }
        (names == *pending
            && lines.get(index).and_then(|line| libtest_count(line)) == Some(pending.len()))
        .then_some(index)
    };
    if !header(lines[first]) {
        return list_end(first).ok_or("unbound libtest diagnostics or case list");
    }
    let mut child = false;
    for (index, line) in lines.iter().enumerate().skip(first + 1) {
        if libtest_start(line) {
            if child {
                return Err("ambiguous nested libtest diagnostics");
            }
            child = true;
        } else if line.starts_with("test result: ") {
            child = false;
        } else if *line == "failures:" && !child {
            if let Some(end) = list_end(index + 1) {
                return Ok(end);
            }
        }
    }
    Err("libtest diagnostics have no matching parent case list")
}

#[derive(Default)]
struct CargoInvocation<'a> {
    group: CargoGroup<'a>,
    paired: BTreeSet<String>,
    list: Option<(usize, BTreeSet<String>)>,
}

impl CargoInvocation<'_> {
    /// Start or extend Cargo's failed-target list, without treating a listing as a rerun hint.
    fn failed_targets(&mut self, line: &str, checks: &mut Checks) -> Evidence<bool> {
        let line = line.trim_start();
        if let Some(count) = cargo_list_count(line).transpose()? {
            self.group.finish(&mut self.paired, checks)?;
            if count == 0 || self.list.replace((count, BTreeSet::new())).is_some() {
                return Err("duplicate or empty Cargo failed-target list");
            }
        } else if line.starts_with("`-")
            || line.starts_with("- `-")
            || (self.list.is_some() && line.starts_with('`'))
        {
            let Some((_, entries)) = &mut self.list else {
                return Err("Cargo failed target outside its list");
            };
            if !entries.insert(target(line.strip_prefix("- ").unwrap_or(line))?) {
                return Err("duplicate Cargo failed-target entry");
            }
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    /// Verify an invocation's list against all and only its completed pairs.
    fn close(&mut self, checks: &mut Checks) -> Evidence<()> {
        self.group.finish(&mut self.paired, checks)?;
        if self
            .list
            .take()
            .is_some_and(|(count, entries)| count != entries.len() || entries != self.paired)
        {
            return Err("Cargo failed-target list differs from paired failures");
        }
        self.paired.clear();
        Ok(())
    }
}

/// Read Cargo's declared number of failed targets.
fn cargo_list_count(line: &str) -> Option<Evidence<usize>> {
    let rest = line.strip_prefix("error: ")?;
    let count = rest
        .strip_suffix(" target failed:")
        .or_else(|| rest.strip_suffix(" targets failed:"))?;
    Some(
        count
            .parse()
            .map_err(|_| "invalid Cargo failed-target count"),
    )
}

/// Match a complete nextest status record, including its wall time and exact binary/case.
fn nextest_status(line: &str) -> Option<(&str, String)> {
    static STATUS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"^[ \t]*(PASS|FAIL|TIMEOUT|SKIP|EXECFAIL|LEAK)[ \t]+",
            r"\[[ \t]*\d+(?:\.\d+)?s\][ \t]+(?:\([ \t]*\d+/[ \t]*\d+\)[ \t]+)?",
            r"(\S+)[ \t]+(\S+)[ \t]*$",
        ))
        .unwrap()
    });
    let parts = STATUS.captures(line)?;
    Some((
        parts.get(1)?.as_str(),
        format!("{} {}", &parts[2], &parts[3]),
    ))
}

#[derive(Default)]
struct Nextest {
    active: bool,
    summary: bool,
    diagnostics: bool,
    can_show_output: bool,
    reds: BTreeSet<String>,
    final_reds: BTreeSet<String>,
    passes: Vec<String>,
}

impl Nextest {
    /// Separate runner status from captured output and require a parent for a final summary.
    fn observe(&mut self, raw: &str) -> Evidence<bool> {
        let line = raw.trim();
        if self.diagnostics {
            if line.starts_with("────") && line.chars().all(|ch| ch == '─') {
                self.diagnostics = false;
                self.can_show_output = false;
            }
            return Ok(true);
        }
        if ["stdout", "stderr", "output"].iter().any(|stream| {
            line.strip_prefix(stream)
                .is_some_and(|rest| rest.trim_start().starts_with("──"))
        }) {
            if !self.can_show_output || self.summary {
                return Err("nextest diagnostics have no runner status");
            }
            self.diagnostics = true;
            return Ok(true);
        }
        if line.starts_with("Nextest run ID ")
            || line.starts_with("Starting ") && line.contains(" tests across ")
        {
            if !self.active || self.summary {
                *self = Self::default();
                self.active = true;
            }
            return Ok(true);
        }
        if let Some(summary) = line.strip_prefix("Summary [") {
            let (_, counts) = summary
                .split_once("run: ")
                .ok_or("invalid nextest summary")?;
            let failed = counts
                .split(", ")
                .filter_map(|part| {
                    let (count, status) = part.split_once(' ')?;
                    matches!(status, "failed" | "timed out" | "exec failed")
                        .then(|| count.parse::<usize>())
                })
                .sum::<Result<usize, _>>()
                .map_err(|_| "invalid nextest summary count")?;
            if self.summary || failed != self.reds.len() {
                return Err("nextest summary differs from its runner failures");
            }
            self.summary = true;
            self.can_show_output = false;
            return Ok(true);
        }
        if let Some((status, selector)) = nextest_status(raw) {
            if train_reds::rust_case(&selector).is_none() {
                return Err("invalid nextest selector");
            }
            self.active = true;
            self.can_show_output = !self.summary && matches!(status, "FAIL" | "TIMEOUT");
            match status {
                "FAIL" | "TIMEOUT" => {
                    if self.summary {
                        if !self.reds.contains(&selector) || !self.final_reds.insert(selector) {
                            return Err("unbound nextest final status");
                        }
                    } else if !self.reds.insert(selector) {
                        return Err("repeated nextest runner failure");
                    }
                }
                "PASS" if !self.summary => self.passes.push(selector),
                "PASS" | "SKIP" => {}
                _ => return Err("unsupported nextest failure status"),
            }
            return Ok(true);
        }
        if ["FAIL", "TIMEOUT", "EXECFAIL"].iter().any(|status| {
            line.strip_prefix(status)
                .is_some_and(|tail| tail.trim_start().starts_with('['))
        }) {
            return Err("invalid nextest failure record");
        }
        Ok(false)
    }
}

/// Collect only attributed runner records, with no partial answer for unsupported evidence.
fn named(log: &str) -> Evidence<Checks> {
    let plain = plain(log);
    let (mut scope, mut lines) = (None, Vec::new());
    for raw in plain.lines() {
        let framed = forge_line(raw);
        let identity = framed.map(|(job, step, _)| (job, step));
        if *scope.get_or_insert(identity) != identity {
            return Err("log mixes job or step identities");
        }
        lines.push(framed.map_or_else(|| timestamped(raw).unwrap_or(raw), |(_, _, line)| line));
    }
    let (mut checks, mut qualified, mut rust_records) =
        (Checks::new(), Vec::new(), BTreeSet::new());
    let (mut cargo, mut nextest) = (CargoInvocation::default(), Nextest::default());
    let (mut pytest_diagnostics, mut index) = (false, 0);
    while let Some(&line) = lines.get(index) {
        index += 1;
        if line == "failures:" && !cargo.group.pending.is_empty() {
            index += libtest_diagnostics(&lines[index..], &cargo.group.pending)?;
            continue;
        }
        if line.starts_with("===") && line.contains("short test summary info") {
            pytest_diagnostics = false;
            continue;
        }
        if line.starts_with("---") && line.contains("Captured ") && line.ends_with("---") {
            pytest_diagnostics = true;
        }
        if pytest_diagnostics {
            continue;
        }
        let in_diagnostics = nextest.diagnostics;
        if nextest.observe(line)? {
            if cargo.group.has_failure() {
                return Err("interleaved Cargo and nextest failures");
            }
            if !in_diagnostics {
                if let Some(("FAIL" | "TIMEOUT", selector)) = nextest_status(line) {
                    qualified.push(line);
                    rust_records.insert(selector);
                }
            }
            continue;
        }
        let trimmed = line.trim_start();
        if let Some(running) = trimmed.strip_prefix("Running ") {
            cargo.group.finish(&mut cargo.paired, &mut checks)?;
            if nextest.active && !nextest.summary {
                return Err("Cargo records inside nextest output");
            }
            nextest = Nextest::default();
            if cargo.list.is_some() {
                return Err("Cargo Running record after its failed-target list");
            }
            if !running.starts_with('`') {
                cargo.group.running = Some(Running::parse(running)?);
            }
        } else if trimmed.starts_with("Finished `") || trimmed.starts_with("Doc-tests ") {
            cargo.close(&mut checks)?;
            if nextest.summary {
                nextest = Nextest::default();
            }
        } else if cargo.failed_targets(line, &mut checks)? {
            continue;
        } else if cargo.group.observe(line)? {
            if cargo.list.is_some() || nextest.active {
                return Err("libtest record outside its Cargo binary");
            }
        } else if line != trimmed
            && (libtest_failure(trimmed).is_some() || trimmed.starts_with("test result: "))
        {
            return Err("libtest record is indented outside runner framing");
        } else if line.starts_with("---- ") && line.ends_with(" ----") {
            return Err("unframed libtest diagnostics");
        } else if !nextest.active
            && !cargo.group.has_failure()
            && (line.starts_with("FAILED tests/") || line.starts_with("ERROR tests/"))
        {
            qualified.push(line);
        }
    }
    if nextest.diagnostics {
        return Err("nextest diagnostics are incomplete");
    }
    if pytest_diagnostics {
        return Err("pytest diagnostics have no runner summary");
    }
    cargo.close(&mut checks)?;
    for name in logs::named_failures(&qualified.join("\n")) {
        if train_reds::valid_node(&name) {
            checks.insert(Check::Pytest(name));
        } else if rust_records.remove(&name) {
            checks.insert(Check::Rust(name));
        } else {
            return Err("invalid named failure selector");
        }
    }
    if !rust_records.is_empty() {
        return Err("nextest failure names could not be verified");
    }
    Ok(checks)
}

/// Read the command for one uniquely named step in the pinned Windows workflow.
fn windows_job(source: &str, job: &str, failed: &str) -> Result<Check, String> {
    use saphyr::{LoadableYamlNode, Yaml};
    let docs = Yaml::load_from_str(source).map_err(|error| error.to_string())?;
    let steps = docs
        .first()
        .and_then(|doc| doc.as_mapping_get("jobs"))
        .and_then(|jobs| jobs.as_mapping_get(job))
        .and_then(|job| job.as_mapping_get("steps"))
        .and_then(Yaml::as_sequence)
        .ok_or("Windows workflow job has no steps")?;
    let mut same = steps
        .iter()
        .filter(|step| step.as_mapping_get("name").and_then(Yaml::as_str) == Some(failed));
    let (Some(step), None) = (same.next(), same.next()) else {
        return Err("failed Windows step is absent or its name is ambiguous".into());
    };
    let run = step
        .as_mapping_get("run")
        .and_then(Yaml::as_str)
        .ok_or("failed Windows step has no command")?;
    let args: Vec<_> = run.split_ascii_whitespace().map(str::to_owned).collect();
    if run.lines().count() != 1 || !valid_cargo(&args) {
        return Err("failed Windows step requires a native replay recipe".into());
    }
    Ok(Check::Cargo(args))
}

/// Accept direct Cargo argv without tests: a test is proven by its own pass line, not by an exit
/// status. Shell syntax and workflow expressions require a separate recipe.
fn valid_cargo(args: &[String]) -> bool {
    matches!(args, [cargo, verb, ..] if cargo == "cargo" && ["check", "build", "clippy", "fmt"].contains(&verb.as_str()))
        && args.iter().all(|word| {
            word.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_./:=,".contains(&byte))
        })
}

/// Replay every open red on this host and, for Windows jobs, on a native Windows host.
pub(super) fn run(
    gh: &mut impl Github,
    head: &str,
    open: &[(Red, Vec<Value>)],
    checkout: &Path,
    python: &dyn Fn() -> Command,
) -> Result<Vec<Replayed>, String> {
    run_with(gh, open, checkout, &mut |platform, checks| match platform {
        Platform::Linux if !cfg!(target_os = "linux") => {
            Err("prior CI: Linux checks require a Linux work host".into())
        }
        Platform::Linux => execute(checkout, checks, python, capture),
        Platform::Windows => route_windows(checkout, head, checks, python),
    })
}

/// Run known checks for each red job of every open attempt, each distinct check once. Every
/// platform's set must pass; an unsupported failure leaves the branch blocked.
pub(super) fn run_with(
    gh: &mut impl Github,
    open: &[(Red, Vec<Value>)],
    checkout: &Path,
    runner: &mut dyn FnMut(Platform, Checks) -> Result<(), String>,
) -> Result<Vec<Replayed>, String> {
    let (mut linux, mut windows) = (Checks::new(), Checks::new());
    for (red, job) in open
        .iter()
        .flat_map(|(red, jobs)| jobs.iter().map(move |job| (red, job)))
    {
        let id = job["id"].as_u64().ok_or("missing failed job ID")?;
        let name = job["name"].as_str().ok_or("missing failed job name")?;
        let refused = |reason: &str| {
            format!(
                "prior CI: run {} job {id} ({}) has no exact replay: {reason}; only a verified full green run on this branch clears it",
                red.run,
                logs::scrub(name)
            )
        };
        let step = one_failed_step(job).map_err(refused)?;
        if name == "ci-gate" && red.jobs.len() > 1 && step == "Gate" {
            continue;
        }
        let windows_key = match name {
            "Rust spawner and worker core tests on Windows" => Some("rust-windows"),
            "Rust pg-worker-core tests on Windows" => Some("rust-windows-core"),
            _ => None,
        };
        let mut selected = failed_log(gh, red, id, name, step, job).map_err(refused)?;
        if let Some(key) = windows_key.filter(|_| selected.is_empty()) {
            let source = super::git::out(
                checkout,
                &[
                    "show",
                    &format!("{}:.github/workflows/tests.yml", red.failed_head),
                ],
            )
            .map_err(|_| refused("pinned Windows workflow object is unavailable"))?;
            selected.insert(windows_job(&source, key, step).map_err(|error| refused(&error))?);
        }
        if selected.is_empty() {
            return Err(refused(
                "the failed step has no named test or Windows Cargo build step",
            ));
        }
        if windows_key.is_some() {
            windows.extend(selected);
        } else {
            linux.extend(selected);
        }
    }
    let mut replayed = Vec::new();
    for (platform, checks) in [(Platform::Linux, linux), (Platform::Windows, windows)] {
        if checks.is_empty() {
            continue;
        }
        runner(platform, checks.clone())?;
        replayed.extend(checks.into_iter().map(|check| Replayed {
            platform,
            check,
            passed: true,
        }));
    }
    Ok(replayed)
}

/// Identify the only unpassed step, checking the complete inventory before skipping Gate.
fn one_failed_step(job: &Value) -> Evidence<&str> {
    let steps = job["steps"].as_array().ok_or("missing step metadata")?;
    let gate = job["name"] == "ci-gate";
    let (mut previous, mut failed) = (0, None);
    for step in steps {
        let name = step["name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
            .ok_or("a step has no name")?;
        let conclusion = step["conclusion"]
            .as_str()
            .ok_or("a step has no conclusion")?;
        if let Some(number) = step["number"].as_u64() {
            if number <= previous || (gate && number != previous + 1) {
                return Err("incomplete or unordered step numbers");
            }
            previous = number;
        } else if gate || conclusion != "skipped" {
            return Err("a step has no number");
        }
        match conclusion {
            "success" | "skipped" | "neutral" => {}
            "failure"
                if failed.is_none()
                    && steps.iter().filter(|step| step["name"] == name).count() == 1 =>
            {
                failed = Some(name);
            }
            _ => return Err("expected exactly one failed step and no other unpassed steps"),
        }
    }
    failed.ok_or("no failed step")
}

/// Run the Windows inventory on a native Windows checkout of the pinned head.
fn route_windows(
    checkout: &Path,
    head: &str,
    checks: Checks,
    python: &dyn Fn() -> Command,
) -> Result<(), String> {
    if cfg!(windows) {
        return execute(checkout, checks, python, capture);
    }
    let host = std::env::var("PLANGRAPH_CI_WINDOWS_HOST").map_err(|_| {
        "prior CI: set PLANGRAPH_CI_WINDOWS_HOST to the native Windows registry host"
    })?;
    route_to(&host, checkout, head, &checks, capture)
}

/// One `host-run` call fetches and checks out the head, then runs the checks in sequence: each
/// gets its own budget and the routing one more.
fn route_to(
    host: &str,
    checkout: &Path,
    head: &str,
    checks: &Checks,
    call: impl FnOnce(&mut Command, Duration) -> std::io::Result<Output>,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(checks).map_err(|error| error.to_string())?;
    let encoded: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut cmd = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    cmd.args(["host-run", "--host", host])
        .arg(checkout)
        .arg(format!(
            "plangraph land-train replay-prior-ci-windows --head {head} --checks {encoded}"
        ));
    let deadline = BUDGET * u32::try_from(checks.len() + 1).unwrap_or(u32::MAX);
    super::super::join_check::check_output(
        call(&mut cmd, deadline).map_err(|error| error.to_string())?,
    )
}

/// Refuse a routed Windows replay if it landed on WSL or on a different checkout.
pub(in crate::land) fn windows_cli(
    head: &str,
    encoded: &str,
    python: &dyn Fn() -> Command,
) -> Result<Vec<String>, String> {
    let checkout = Path::new(".");
    if !cfg!(windows) || super::git::out(checkout, &["rev-parse", "HEAD"])? != head {
        return Err("prior CI: expected the pinned head on native Windows".into());
    }
    if encoded.len() > 100_000
        || !encoded.len().is_multiple_of(2)
        || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("prior CI: invalid Windows replay inventory".into());
    }
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&encoded[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let checks: Checks = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if checks.is_empty() {
        return Err("prior CI: empty Windows replay inventory".into());
    }
    execute(checkout, checks, python, capture)?;
    Ok(vec![format!("native Windows prior CI passed on {head}")])
}

/// A named test counts only by its own pass line: a skipped, ignored or missing test prints none.
fn reported(check: &Check, stdout: &str, stderr: &str) -> bool {
    match check {
        Check::Pytest(node) => {
            let pass = format!("PASSED {node}");
            stdout
                .lines()
                .any(|line| line == pass || line.starts_with(&format!("{pass} ")))
        }
        Check::Rust(selector) => {
            let mut nextest = Nextest::default();
            plain(stderr)
                .lines()
                .all(|line| nextest.observe(line).is_ok())
                && !nextest.diagnostics
                && nextest.reds.is_empty()
                && matches!(nextest.passes.as_slice(), [pass] if pass == selector)
        }
        Check::Cargo(_) => true,
    }
}

/// Execute the exact selector and require a successful command and its own passing result.
fn execute(
    checkout: &Path,
    checks: Checks,
    python: &dyn Fn() -> Command,
    mut capture: impl FnMut(&mut Command, Duration) -> std::io::Result<Output>,
) -> Result<(), String> {
    for check in checks {
        let mut command = match &check {
            Check::Pytest(node) if train_reds::valid_node(node) => {
                let mut cmd = python();
                cmd.args(["-B", "-m", "pytest", "-q", "--color=no", "-rp", "--", node]);
                cmd
            }
            Check::Rust(selector) if train_reds::rust_case(selector).is_some() => {
                let (binary, test) = selector.split_once(' ').unwrap();
                let package = binary.split("::").next().unwrap_or(binary);
                let manifest = crate::fast_check_packages::packages(checkout, &[], true, false)?
                    .into_iter()
                    .find(|entry| entry.name == package)
                    .ok_or_else(|| format!("prior CI: no Cargo manifest for {package}"))?
                    .manifest;
                let mut cmd = Command::new("cargo");
                cmd.args([
                    "nextest",
                    "run",
                    "--manifest-path",
                    &manifest,
                    "--no-tests=fail",
                    "--status-level=pass",
                    "--retries=0",
                    "-E",
                    &format!("binary_id(={binary}) & test(={test})"),
                ]);
                cmd
            }
            Check::Cargo(args) if valid_cargo(args) => {
                let mut cmd = Command::new(&args[0]);
                cmd.args(&args[1..]);
                cmd
            }
            _ => return Err("prior CI: invalid replay selector".into()),
        };
        let cwd = if matches!(check, Check::Cargo(_)) {
            checkout.join("rust")
        } else {
            checkout.to_path_buf()
        };
        crate::fast_checks::replay::scrub_test_env(&mut command);
        command.current_dir(cwd);
        pg_worker_core::priority::apply(&mut command, pg_worker_core::priority::Class::BUILD);
        let output = capture(&mut command, BUDGET).map_err(|error| error.to_string())?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reported = reported(&check, &stdout, &stderr);
        super::super::join_check::check_output(output)?;
        if !reported {
            return Err(format!("prior CI: {check:?} did not report a passing test"));
        }
        println!("prior CI replay passed: {check:?}");
    }
    Ok(())
}

#[cfg(test)]
#[path = "replay_tests.rs"]
pub(super) mod tests;
