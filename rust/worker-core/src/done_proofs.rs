//! The done-point proofs of an item, `done.d/<project>/<ID>.toml`, and the rule that judges them.
//!
//! The pull-request gate, both review routes and the note of a landed part all judge them here.

mod source;

use crate::{host_command, workspace_resolver::git_command};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{env, fs, path::Path, path::PathBuf, sync::LazyLock, time::Duration, time::Instant};

/// The folder that holds one proof file per item; a repository without it has not adopted the rule.
pub const DIR: &str = "done.d";
/// The rule is on for a range whose base commit holds this file.
pub const ADOPTION: &str = "done.d/README.md";
const SNAPSHOT: &str = "PLANGRAPH_KEEPER_SNAPSHOT";
const PUBLISHED: &str = ".local/share/plangraph/plan.snapshot.json";
const GIT_TIMEOUT: Duration = Duration::from_secs(60);
/// The longest a gate or review spends on the Git reads of one range.
const RANGE_TIMEOUT: Duration = Duration::from_secs(600);
const GIT_OUTPUT: usize = 16 * 1024 * 1024;

/// One done point as the proof file states it.
#[derive(Debug, PartialEq, Eq)]
pub struct Point {
    pub text: String,
    /// `proved`, `live` or `missing`.
    pub state: String,
    /// `path::test_or_function` for a proved point, the fact to read for a live one.
    pub proof: String,
}

/// The path of an item's proof file; two projects may use the same item ID.
pub fn file_of(key: &str) -> String {
    match key.split_once(':') {
        Some((project, id)) => format!("{DIR}/{project}/{id}.toml"),
        None => format!("{DIR}/{key}.toml"),
    }
}

/// Compare points word for word, ignoring line wraps and the closing punctuation.
pub fn normalize(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_end_matches(['.', ';', ' ']).to_owned()
}

/// Split a done text at semicolons and sentence ends outside brackets and code spans.
pub fn points(done: &str) -> Vec<String> {
    let chars: Vec<char> = done.chars().collect();
    let (mut found, mut current) = (Vec::new(), String::new());
    let (mut depth, mut code) = (0_usize, false);
    for (index, &c) in chars.iter().enumerate() {
        current.push(c);
        match c {
            '`' => code = !code,
            '(' | '[' if !code => depth += 1,
            ')' | ']' if !code => depth = depth.saturating_sub(1),
            _ => {}
        }
        let rest = &chars[index + 1..];
        // A sentence may start with a code span, a quote or a number, so only lower case goes on.
        let sentence_end = matches!(c, '.' | '!' | '?')
            && rest.first().is_some_and(|next| next.is_whitespace())
            && rest
                .iter()
                .find(|next| !next.is_whitespace())
                .is_some_and(|next| !next.is_lowercase());
        // Keeper also starts its `Live:` clause on a new line.
        let live_line = c == '\n'
            && rest
                .iter()
                .collect::<String>()
                .trim_start()
                .starts_with("Live:");
        if !code && depth == 0 && (c == ';' || sentence_end || live_line) {
            found.push(std::mem::take(&mut current));
        }
    }
    found.push(current);
    found
        .iter()
        .map(|point| normalize(point))
        .filter(|point| !point.is_empty())
        .collect()
}

/// Read a proof file into its item key and points.
pub fn parse(text: &str) -> Result<(String, Vec<Point>), String> {
    let table: toml::Table = text.parse().map_err(|error| format!("{error}"))?;
    let item = table
        .get("item")
        .and_then(toml::Value::as_str)
        .ok_or("`item` must name the item key")?;
    let entries = table
        .get("point")
        .and_then(toml::Value::as_array)
        .ok_or("no [[point]] table")?;
    let points = entries
        .iter()
        .map(|entry| {
            let field = |name: &str| entry.get(name).and_then(toml::Value::as_str);
            let text = field("text")
                .map(normalize)
                .filter(|text| !text.is_empty())
                .ok_or("a [[point]] has no `text`")?;
            let state = field("state")
                .filter(|state| matches!(*state, "proved" | "live" | "missing"))
                .ok_or_else(|| {
                    format!("point \"{text}\": `state` must be proved, live or missing")
                })?;
            Ok(Point {
                text,
                state: state.to_owned(),
                proof: field("proof").unwrap_or_default().trim().to_owned(),
            })
        })
        .collect::<Result<_, String>>()?;
    Ok((item.to_owned(), points))
}

/// A proof file for the writer to fill in: every point of the done text, marked missing.
pub fn draft(key: &str, done: &str) -> String {
    let quoted = |text: &str| toml::Value::String(text.to_owned()).to_string();
    let mut draft = format!("item = {}\n", quoted(key));
    for point in points(done) {
        draft.push_str(&format!(
            "\n[[point]]\ntext = {}\nstate = \"missing\"\nproof = \"\"\n",
            quoted(&point)
        ));
    }
    draft
}

/// The Keeper snapshot items and a warning about an unreadable published copy.
pub type Snapshot = (Option<Vec<Value>>, Option<String>);

/// The items of the configured snapshot, else of the published one.
pub fn snapshot() -> Result<Snapshot, String> {
    let configured = env::var_os(SNAPSHOT);
    let Some(path) = configured
        .clone()
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(PUBLISHED)))
    else {
        return Ok((None, None));
    };
    if configured.is_none() && !path.exists() {
        return Ok((None, None));
    }
    let read = fs::read(&path)
        .map_err(|error| error.to_string())
        .and_then(|data| serde_json::from_slice::<Value>(&data).map_err(|error| error.to_string()))
        .and_then(
            |mut snapshot| match snapshot.get_mut("items").map(Value::take) {
                Some(Value::Array(items)) => Ok(items),
                _ => Err("missing items array".to_owned()),
            },
        );
    match read {
        Ok(items) => Ok((Some(items), None)),
        Err(error) if configured.is_some() => Err(format!("{SNAPSHOT}: {error}")),
        Err(error) => Ok((
            None,
            Some(format!("published Keeper snapshot not read: {error}")),
        )),
    }
}

/// Run one bounded Git command; a failure is never read as an absent file.
fn git(root: &Path, args: &[&str], until: Instant) -> Result<String, String> {
    let timeout = GIT_TIMEOUT.min(until.saturating_duration_since(Instant::now()));
    let mut command = git_command(root);
    command.arg("--no-replace-objects").args(args);
    let output = host_command::capture_with_stdout_limit(&mut command, timeout, GIT_OUTPUT)
        .map_err(|error| format!("git {} failed: {error}", args[0]))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn commit(root: &Path, revision: &str, until: Instant) -> Result<String, String> {
    let spec = format!("{revision}^{{commit}}");
    git(
        root,
        &["rev-parse", "--verify", "--end-of-options", &spec],
        until,
    )
    .map(|sha| sha.trim().to_owned())
}

/// A file of a commit; `None` when the commit does not hold the path.
fn show(root: &Path, commit: &str, path: &str, until: Instant) -> Result<Option<String>, String> {
    if git(
        root,
        &["ls-tree", "--full-tree", "--name-only", commit, "--", path],
        until,
    )?
    .is_empty()
    {
        return Ok(None);
    }
    git(root, &["show", &format!("{commit}:{path}")], until).map(Some)
}

/// Whether the revision holds the file that switches the rule on.
pub fn adopted(root: &Path, revision: &str, until: Instant) -> Result<bool, String> {
    let commit = commit(root, revision, until)?;
    Ok(show(root, &commit, ADOPTION, until)?.is_some())
}

/// Reads one file of the judged commit; `None` when the commit does not hold the path.
pub type Reader<'a> = &'a mut dyn FnMut(&str) -> Result<Option<String>, String>;

/// What one proof file holds, each entry already judged against the commit it came from.
///
/// It carries everything the rule needs, so it can be judged once where Git may be read and
/// compared with a done text later where it may not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    key: String,
    content: Content,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Content {
    Absent,
    Unusable(String),
    Entries(Vec<Entry>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    text: String,
    state: String,
    fault: Option<String>,
}

/// Why `path::name` or `path::scope::name` does not point at a test or function of the commit.
fn unresolved(proof: &str, read: Reader) -> Result<Option<String>, String> {
    let Some((path, name)) = proof.split_once("::") else {
        return Ok(Some(format!(
            "proof \"{proof}\" is not path::test_or_function"
        )));
    };
    // Git rejects such a path, which would end the check before it names the item and point.
    if path.starts_with(':') || path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Ok(Some(format!(
            "proof \"{proof}\" does not name a file of the repository"
        )));
    }
    let Some(text) = read(path)? else {
        return Ok(Some(format!(
            "proof path {path} does not exist in the head"
        )));
    };
    let names: Vec<&str> = name.split("::").collect();
    Ok(match source::defines(path, &text, &names) {
        Ok(true) => None,
        Ok(false) => Some(format!("{name} is not a test or function in {path}")),
        Err(reason) => Some(reason),
    })
}

/// Judge the proof file of `key` (`None` when the commit holds none) against what `read` returns.
pub fn judge(key: &str, file: Option<&str>, read: Reader) -> Result<Facts, String> {
    let path = file_of(key);
    let content = match file {
        None => Content::Absent,
        Some(text) => match parse(text) {
            Ok((item, points)) if item == key => {
                let mut entries = Vec::new();
                for point in points {
                    let fault = match point.state.as_str() {
                        "missing" => Some("is missing".to_owned()),
                        "live" => point
                            .proof
                            .is_empty()
                            .then(|| "names no live fact to read".to_owned()),
                        _ => unresolved(&point.proof, read)?,
                    };
                    entries.push(Entry {
                        text: point.text,
                        state: point.state,
                        fault,
                    });
                }
                Content::Entries(entries)
            }
            Ok((item, _)) => Content::Unusable(format!("{path} names another item, {item}")),
            Err(error) => Content::Unusable(format!("{path}: {error}")),
        },
    };
    Ok(Facts {
        key: key.to_owned(),
        content,
    })
}

/// Read an item's proof file at `revision` and judge every entry before `until`.
pub fn read(root: &Path, revision: &str, key: &str, until: Instant) -> Result<Facts, String> {
    let commit = commit(root, revision, until)?;
    let file = show(root, &commit, &file_of(key), until)?;
    judge(key, file.as_deref(), &mut |path| {
        show(root, &commit, path, until)
    })
}

impl Facts {
    /// The wanted points; without a done text, the points of the file itself.
    fn wanted(&self, done: &[String]) -> Vec<String> {
        match &self.content {
            Content::Entries(entries) if done.is_empty() => {
                entries.iter().map(|entry| entry.text.clone()).collect()
            }
            _ => done.to_vec(),
        }
    }

    /// What is wrong with the entries of one wanted point; empty means proved.
    fn point_faults(&self, wanted: &[String], index: usize) -> Vec<String> {
        let Content::Entries(entries) = &self.content else {
            return vec!["has no proof".to_owned()];
        };
        let want = &wanted[index];
        // Keeper reads only the `Live:` clause after the rollout, so only its points may wait.
        let after_live = wanted[..=index]
            .iter()
            .any(|point| point.starts_with("Live:"));
        let mut found = entries
            .iter()
            .filter(|entry| &entry.text == want)
            .peekable();
        if found.peek().is_none() {
            return vec!["has no proof".to_owned()];
        }
        found
            .filter_map(|entry| {
                if entry.state == "live" && !after_live {
                    Some("is not in the Live clause, so it needs a test or function".to_owned())
                } else {
                    entry.fault.clone()
                }
            })
            .collect()
    }

    /// The wanted points without a valid proof.
    pub fn unproved(&self, done: &[String]) -> Vec<String> {
        let wanted = self.wanted(done);
        (0..wanted.len())
            .filter(|&index| !self.point_faults(&wanted, index).is_empty())
            .map(|index| wanted[index].clone())
            .collect()
    }

    /// Every reason to refuse `Plan-Item`, each naming the item and, where one exists, the point.
    pub fn faults(&self, done: &[String]) -> Vec<String> {
        let key = &self.key;
        let wanted = self.wanted(done);
        let mut faults = Vec::new();
        match &self.content {
            Content::Absent => faults.push(format!(
                "{key}: no proof file {}; write it from `pg-policy --done-proofs-draft {key}`",
                file_of(key)
            )),
            Content::Unusable(reason) => faults.push(format!("{key}: {reason}")),
            Content::Entries(_) if wanted.is_empty() => {
                faults.push(format!("{key}: {} names no point", file_of(key)))
            }
            Content::Entries(_) => {}
        }
        for (index, want) in wanted.iter().enumerate() {
            faults.extend(
                self.point_faults(&wanted, index)
                    .into_iter()
                    .map(|fault| format!("{key}: done point \"{want}\": {fault}")),
            );
        }
        if let Content::Entries(entries) = &self.content {
            for entry in entries {
                if !wanted.contains(&entry.text) {
                    faults.push(format!(
                        "{key}: \"{}\" is not a point of the done text (the text changed or was reworded)",
                        entry.text
                    ));
                }
            }
        }
        faults
    }
}

/// Decode trailing trailer paragraphs, preserving continued values as a single trailer.
pub fn trailer_values(message: &str, label: &str) -> Vec<String> {
    static PARAGRAPH: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\n[ \t]*\n").unwrap());
    static TRAILER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^[A-Za-z0-9][A-Za-z0-9-]*:[ \t]*\S").unwrap());
    let paragraphs: Vec<_> = PARAGRAPH.split(message.trim_matches('\n')).collect();
    let mut values = Vec::new();
    for paragraph in paragraphs.iter().skip(1).rev() {
        if paragraph.is_empty()
            || !paragraph
                .lines()
                .enumerate()
                .all(|(i, line)| TRAILER.is_match(line) || (i > 0 && line.starts_with([' ', '\t'])))
        {
            break;
        }
        let mut matched = false;
        for line in paragraph.lines() {
            if line.starts_with([' ', '\t']) {
                if matched {
                    if let Some(value) = values.last_mut() {
                        let value: &mut String = value;
                        value.push(' ');
                        value.push_str(line.trim());
                    }
                }
            } else {
                let (key, value) = line.split_once(':').expect("validated trailer");
                matched = key.eq_ignore_ascii_case(label);
                if matched {
                    values.push(value.trim().to_owned());
                }
            }
        }
    }
    values
}

/// The keys that commits of the range name with the trailer.
pub fn claimed(
    root: &Path,
    base: &str,
    head: &str,
    trailer: &str,
    until: Instant,
) -> Result<Vec<String>, String> {
    let range = format!("{base}..{head}");
    let log = git(
        root,
        &[
            "log",
            "--no-notes",
            "-z",
            "--format=%B",
            "--end-of-options",
            &range,
            "--",
        ],
        until,
    )?;
    let mut keys = Vec::new();
    for message in log.split_terminator('\0') {
        // Read as the Keeper reads them: every trailing trailer paragraph, not only the last.
        keys.extend(
            trailer_values(message, trailer)
                .into_iter()
                .filter(|key| !key.is_empty()),
        );
    }
    keys.sort();
    keys.dedup();
    Ok(without_bare_twins(keys))
}

/// Drops a bare item ID when the same range also names it as `project:ID`: one item, one claim.
fn without_bare_twins(keys: Vec<String>) -> Vec<String> {
    let qualified: Vec<&str> = keys
        .iter()
        .filter_map(|key| key.split_once(':').map(|(_, id)| id))
        .collect();
    keys.iter()
        .filter(|key| key.contains(':') || !qualified.contains(&key.as_str()))
        .cloned()
        .collect()
}

/// The verdict of the rule on a range.
#[derive(Default)]
pub struct Report {
    pub refusals: Vec<String>,
    /// What could not be checked; a warning refuses nothing.
    pub warnings: Vec<String>,
}

/// Judge every `Plan-Item` claim of the range, and refuse a range that only names a part.
///
/// The rule is on when the base commit holds `done.d/README.md`; the range cannot switch it off.
/// With a Keeper snapshot the done text is the measure. Without one, as in hosted CI, only the
/// points the proof file lists are judged and the report warns that completeness is not checked.
pub fn check(root: &Path, base: &str, head: &str) -> Result<Report, String> {
    let mut report = Report::default();
    let until = Instant::now() + RANGE_TIMEOUT;
    if !adopted(root, base, until)? {
        return Ok(report);
    }
    let keys = claimed(root, base, head, "Plan-Item", until)?;
    for part in claimed(root, base, head, "Plan-Item-Part", until)? {
        if !keys.contains(&part) {
            report.refusals.push(format!(
                "{part}: the range names only a part of the item; a pull request completes its item. Stay on the item's branch until the item is complete, or name the whole item with Plan-Item and its done.d file"
            ));
        }
    }
    let (items, warning) = snapshot()?;
    report.warnings.extend(warning);
    for key in keys {
        if !key.contains(':') {
            // Keeper closes an item on its bare ID too, and no proof file is looked up for one.
            let judged = items.as_ref().is_none_or(|items| {
                items.iter().any(|item| {
                    item["key"]
                        .as_str()
                        .and_then(|full| full.split_once(':'))
                        .is_some_and(|(_, id)| id == key)
                        && !matches!(item["state"].as_str(), Some("done" | "cancelled"))
                        && !points(item["done_criteria"].as_str().unwrap_or_default()).is_empty()
                })
            });
            if judged {
                report.refusals.push(format!(
                    "{key}: name the item as project:ID, so its done points can be checked"
                ));
            } else {
                report.warnings.push(format!(
                    "{key}: not a project:ID key, so its done points are not checked"
                ));
            }
            continue;
        }
        let done = match &items {
            Some(items) => {
                let Some(item) = items.iter().find(|item| item["key"].as_str() == Some(&key))
                else {
                    report.warnings.push(format!(
                        "{key}: completeness not checked (not in the snapshot)"
                    ));
                    report
                        .refusals
                        .extend(read(root, head, &key, until)?.faults(&[]));
                    continue;
                };
                // A closed item in the range is landed history, not a claim of this change.
                if matches!(item["state"].as_str(), Some("done" | "cancelled")) {
                    continue;
                }
                points(item["done_criteria"].as_str().unwrap_or_default())
            }
            None => {
                report.warnings.push(format!(
                    "{key}: completeness not checked (no Keeper snapshot)"
                ));
                Vec::new()
            }
        };
        report
            .refusals
            .extend(read(root, head, &key, until)?.faults(&done));
    }
    if !report.refusals.is_empty() {
        report.refusals.push(
            "Finish the item on the same branch: a pull request completes its item, with a proof for every done point."
                .to_owned(),
        );
    }
    Ok(report)
}

/// The part of a review question that shows the proofs of a range; an error when the gate refuses.
///
/// `embed` puts the file contents into the question. A split review names the files instead,
/// because every part would pay for the whole text.
pub fn review_section(root: &Path, base: &str, head: &str, embed: bool) -> Result<String, String> {
    let until = Instant::now() + RANGE_TIMEOUT;
    let report = check(root, base, head)?;
    if !report.refusals.is_empty() {
        return Err(format!(
            "the done-point proofs are refused:\n{}",
            report.refusals.join("\n")
        ));
    }
    let changed = git(
        root,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "--diff-filter=d",
            "--no-relative",
            "-z",
            base,
            head,
            "--",
            // The caller may stand below the root.
            &format!(":(top){DIR}"),
        ],
        until,
    )?;
    let mut paths: Vec<String> = changed.split('\0').map(str::to_owned).collect();
    let keys = claimed(root, base, head, "Plan-Item", until)?;
    paths.extend(keys.iter().map(|key| file_of(key)));
    paths.retain(|path| path.ends_with(".toml"));
    paths.sort();
    paths.dedup();
    let head = commit(root, head, until)?;
    let mut section = String::new();
    for path in paths {
        let Some(text) = show(root, &head, &path, until)? else {
            continue;
        };
        if embed {
            section.push_str(&format!("\n----- {path} -----\n{}\n", text.trim_end()));
        } else {
            section.push_str(&format!("\n{path}"));
        }
    }
    if section.is_empty() {
        return Ok(section);
    }
    let shown = if embed {
        "Done-point proofs of this range."
    } else {
        "Done-point proofs of this range; read these files in the checkout."
    };
    Ok(format!(
        "{shown} Check that the named test or function of each `proved` point really shows that point. One that does not is a finding. A `live` point of the Live clause is proved after the rollout and is not a finding.{section}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_end_at_semicolons_and_sentences_only_outside_brackets_and_code() {
        assert_eq!(
            points("A (b; c. D) holds; `x; y` prints v1.5 e.g. this.\nThen it stops."),
            [
                "A (b; c. D) holds",
                "`x; y` prints v1.5 e.g. this",
                "Then it stops"
            ]
        );
        assert_eq!(
            points("The check passes. `state` survives. \"Done\" shows. 3 runs pass."),
            [
                "The check passes",
                "`state` survives",
                "\"Done\" shows",
                "3 runs pass"
            ]
        );
        assert!(points("  ").is_empty());
    }

    #[test]
    fn a_draft_reads_back_with_every_point_missing() {
        let done = "It says \"no\" at C:\\x; it stops.";
        let (item, found) = parse(&draft("demo:A", done)).unwrap();
        assert_eq!(item, "demo:A");
        assert_eq!(
            found.iter().map(|p| p.text.clone()).collect::<Vec<_>>(),
            points(done)
        );
        assert!(found.iter().all(|point| point.state == "missing"));
    }

    #[test]
    fn an_unknown_state_is_an_error_that_names_the_point() {
        let error = parse("item=\"demo:A\"\n[[point]]\ntext=\"p\"\nstate=\"done\"\n").unwrap_err();
        assert!(error.contains("\"p\""), "{error}");
    }

    #[test]
    fn a_bare_id_beside_its_qualified_form_is_one_claim() {
        let keys = |list: &[&str]| list.iter().map(|k| k.to_string()).collect::<Vec<_>>();
        assert_eq!(
            without_bare_twins(keys(&["A", "demo:A", "B"])),
            keys(&["demo:A", "B"])
        );
        assert_eq!(without_bare_twins(keys(&["A", "B"])), keys(&["A", "B"]));
    }

    #[test]
    fn two_projects_keep_their_own_file_for_one_item_id() {
        assert_eq!(file_of("demo:A"), "done.d/demo/A.toml");
        assert_eq!(file_of("peer:A"), "done.d/peer/A.toml");
    }
}
