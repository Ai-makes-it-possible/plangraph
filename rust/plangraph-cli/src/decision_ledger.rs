//! Select an authority for decisions and transfer the protected log through the Keeper.
pub(crate) use crate::keeper_policy::deploy_hold::retirement_targets;
use crate::{keeper_events::Client, land::finish_row};
use pg_worker_core::review_split::{decision_lines, decision_segments};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
mod operator;
#[cfg(unix)]
pub(crate) use operator::oversight_row;
mod spawn_base;
mod text;
pub(crate) mod transfer;

/// Put the same unclosed fence before, inside and after a decision table.
#[cfg(test)]
pub(crate) fn open_fence_positions(row: &str) -> [(usize, String); 3] {
    let header = "| id | project | decision | by | why |\n|---|---|---|---|---|\n";
    [
        (1, format!("~~~\n{header}{row}\n")),
        (3, format!("{header}~~~\n{row}\n")),
        (4, format!("{header}{row}\n~~~\n")),
    ]
}

pub(crate) const DOCUMENT_LIMIT: u64 = 64 * 1024 * 1024;
const FROZEN_ID_DIGIT_LIMIT: usize = 4300;
const USAGE: &str = "usage: plangraph decision text [--data-repo DIR] [D-ID...] | decision record [options] | decision import --data-repo DIR --commit SHA [--next N] [--apply] | decision export [--out FILE] [--partial | --verified-receipt] | decision check-spawn-base D-ID BASE ORIGIN";

/// Ignore numeric padding while preserving the letter suffix and at least one digit.
fn id_key(id: &str) -> &str {
    let unpadded = id.trim_start_matches('0');
    if unpadded.len() < id.len() && !unpadded.starts_with(|ch: char| ch.is_ascii_digit()) {
        &id[id.len() - unpadded.len() - 1..]
    } else {
        unpadded
    }
}

/// A physical row, with its identifier and project cell exactly where the log puts them.
pub(crate) fn row_cells(line: &str) -> Option<(&str, &str)> {
    let mut cells = line.strip_prefix("| D-")?.split('|');
    let id = cells.next()?.trim();
    let digits = id.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((id, cells.next()?.trim()))
}

/// Find one canonical all-digit ID in both authority views of the same bytes.
fn active_numbered_row<'a>(
    log: &DecisionLog<'a>,
    id: &str,
    exact: bool,
) -> Result<&'a str, String> {
    fn digits(line: &str) -> Option<&str> {
        let (digits, _) = line.strip_prefix("| D-")?.split_once(" |")?;
        (!digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit())).then_some(digits)
    }

    let requested = id.strip_prefix("D-").ok_or("invalid decision ID")?;
    if requested.is_empty()
        || requested.parse::<u64>().is_err()
        || !requested.bytes().all(|digit| digit.is_ascii_digit())
    {
        return Err("invalid decision ID".into());
    }
    let key = id_key(requested);
    let unique = |lines: &mut dyn Iterator<Item = &'a str>| {
        let mut row = None;
        for line in lines {
            if let Some(number) = digits(line) {
                if number.len() > FROZEN_ID_DIGIT_LIMIT {
                    return Err("decision document has an unreadable historical ID");
                }
                if id_key(number) == key && row.replace(line).is_some() {
                    return Err("decision row is ambiguous");
                }
            }
        }
        row.ok_or("decision row is missing")
    };
    let strict = unique(&mut log.lines())?;
    let legacy = unique(&mut log.legacy_lines())?;
    if !std::ptr::eq(strict, legacy) || exact && digits(strict) != Some(requested) {
        return Err("decision row differs from its historical occurrence or spelling".into());
    }
    Ok(strict)
}

/// Bind a proof to exactly one occurrence, also counting the reserved quoted IDs.
pub(crate) fn close_proof_row<'a>(
    log: &DecisionLog<'a>,
    id: &str,
    exact: bool,
) -> Result<&'a str, String> {
    let row = active_numbered_row(log, id, exact)?;
    let key = id_key(&id[2..]);
    let mut occurrences = decision_segments(log.raw())
        .map(|(line, _)| line)
        .filter(|line| row_cells(line).is_some_and(|(number, _)| id_key(number) == key));
    if !occurrences
        .next()
        .is_some_and(|line| std::ptr::eq(line, row))
        || occurrences.next().is_some()
    {
        return Err("decision row is missing or duplicated".into());
    }
    if is_retired(&log.authorization_retired(), id)
        || self_retired(row.split('|').nth(3).unwrap_or_default())
    {
        return Err("decision row is withdrawn or superseded".into());
    }
    Ok(row)
}

/// Remove an LF or CRLF delimiter from a physical record, retaining any other bytes.
pub(crate) fn physical_body(segment: &str) -> &str {
    segment
        .strip_suffix("\r\n")
        .or_else(|| segment.strip_suffix('\n'))
        .unwrap_or(segment)
}

/// Return the first bad line without replacing any of the input bytes.
pub(crate) fn log_text(bytes: &[u8]) -> Result<&str, String> {
    for (index, line) in bytes.split(|&byte| byte == b'\n').enumerate() {
        if std::str::from_utf8(line).is_err() || line.contains(&0) || line.contains(&b'\r') {
            return Err(format!(
                "invalid UTF-8, NUL or carriage return in decision log line {}",
                index + 1
            ));
        }
    }
    std::str::from_utf8(bytes).map_err(|_| "invalid UTF-8 in decision log".into())
}

/// The transfer digest covers the original bytes, including the last line ending.
pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// A staged piece of one immutable blob, numbered from one.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Part {
    pub blob_sha256: String,
    pub part: u32,
    pub parts: u32,
    pub content: String,
}

/// The closing request binds the immutable blob to its revision and ID floor.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Import {
    pub blob_sha256: String,
    pub commit_sha: String,
    pub parts: u32,
    pub next_id: i64,
}

/// Dispatch the decision CLI verbs.
pub fn run(env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    let result = match args.split_first() {
        Some((verb, _)) if verb == "record" => return crate::decision_record::run(env, args),
        Some((verb, rest)) if verb == "import" => transfer::import(env, rest),
        Some((verb, rest)) if verb == "export" => transfer::export(env, rest),
        Some((verb, rest)) if verb == "text" => text::run(env, rest),
        Some((verb, rest)) if verb == "check-spawn-base" => spawn_base::run(env, rest),
        Some((verb, rest)) if verb == "spawn-base-admission" => {
            spawn_base::admission_report(env, rest)
        }
        Some((verb, rest)) if verb == "check-review-seat" => operator::review(env, rest),
        Some((verb, rest)) if verb == "review-seat-order" => operator::review_bridge(env, rest),
        Some((verb, rest)) if verb == "saved-seat-order" => operator::saved_seat(env, rest),
        Some((verb, rest)) if verb == "ready-seat-order" => operator::ready_seat(env, rest),
        Some((verb, rest)) if verb == "oversight-store-grant" => operator::store_grant(env, rest),
        Some((verb, rest)) if verb == "mint-oversight-local" => operator::mint(rest),
        Some((verb, rest)) if verb == "check-oversight-grant" => operator::oversight(env, rest),
        Some((verb, rest)) if verb == "check-claimed-close" => operator::claimed_close(rest),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("decision: {reason}");
            1
        }
    }
}

/// Client-side source selection, read once per operation.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Log,
    Keeper,
}

/// Choose a configured source without resolving credentials or querying the Keeper.
pub(crate) fn source(home: &Path, env: &BTreeMap<String, String>) -> Result<Source, String> {
    Ok(config(home, env)?.keeper.decision_source)
}

/// Resolve site configuration against the caller's home and effective environment.
pub(crate) fn config(
    home: &Path,
    env: &BTreeMap<String, String>,
) -> Result<crate::site::config::SiteConfig, String> {
    use crate::site::config::{SiteConfig, DEFAULT_PATH, ENV_VAR};
    let path = env
        .get(ENV_VAR)
        .filter(|path| !path.is_empty())
        .map_or_else(|| home.join(DEFAULT_PATH), std::path::PathBuf::from);
    SiteConfig::load_from(&path)
}

/// Use the caller's authenticated Keeper credentials or the configured router profile.
pub(crate) fn login(
    home: &Path,
    env: &BTreeMap<String, String>,
) -> Result<(Client, &'static str), String> {
    if env.contains_key("PG_URL") || env.contains_key("PG_TOKEN_FILE") {
        return Client::new(env).map(|client| (client, "from the environment"));
    }
    let (credentials, _) =
        crate::site::keeper_as::profile_env(home, &config(home, env)?, "router")?;
    Client::new(&credentials).map(|client| (client, "router"))
}

/// Read the full Keeper document or an append page and require authoritative visibility.
pub(crate) fn read(client: &Client, query: &str, profile: &str) -> Result<Value, String> {
    read_response(client, query, profile, false)
}

/// Read a ledger view, allowing filtered output only for a caller proving its own append.
pub(crate) fn read_response(
    client: &Client,
    query: &str,
    profile: &str,
    partial: bool,
) -> Result<Value, String> {
    let result: Value = client
        .get_bounded(&format!("v1/decision_document{query}"), DOCUMENT_LIMIT)
        .map_err(|error| format!("Keeper decision source, profile {profile}: {error}"))?;
    validate_response(&result, profile, partial)?;
    Ok(result)
}

/// Check a ledger reply's source and visibility before using any of its fields.
fn validate_response(result: &Value, profile: &str, partial: bool) -> Result<(), String> {
    if result["source"] != "keeper" {
        return Err(format!("Keeper decision source, profile {profile}: Keeper is not serving the ledger as its decision source"));
    }
    if (!partial && result["partial"].as_bool() != Some(false))
        || result["withheld"]
            .as_u64()
            .is_none_or(|count| count > 0 && !partial)
    {
        return Err(format!("Keeper decision source, profile {profile}: decision document is partial or missing visibility information"));
    }
    Ok(())
}

/// Load decisions for an authority check, refusing a stale, partial or unreadable Keeper.
pub(crate) fn read_document(home: &Path, env: &BTreeMap<String, String>) -> Result<String, String> {
    let (client, profile) =
        login(home, env).map_err(|error| format!("Keeper decision source: {error}"))?;
    document_text(&read(&client, "", profile)?, profile)
}

/// Read the document and authenticated GO IDs at the same Keeper position.
pub(crate) fn read_go_document(
    home: &Path,
    env: &BTreeMap<String, String>,
) -> Result<(String, BTreeSet<String>), String> {
    let (client, profile) =
        login(home, env).map_err(|error| format!("Keeper decision source: {error}"))?;
    let response = read(&client, "?router_gos=1", profile)?;
    let router_gos = serde_json::from_value(response["router_gos"].clone()).map_err(|error| {
        format!("Keeper decision source, profile {profile}: invalid router GO IDs: {error}")
    })?;
    Ok((document_text(&response, profile)?, router_gos))
}

/// Require the text payload of a complete decision document response.
fn document_text(response: &Value, profile: &str) -> Result<String, String> {
    let text = response["document"]
        .as_str()
        .ok_or_else(|| format!("Keeper decision source, profile {profile}: document missing"))?;
    DecisionLog::parse(text)?;
    Ok(text.to_owned())
}

/// A validated view shared by all row lookups and retirement checks.
pub(crate) struct DecisionLog<'a> {
    raw: &'a str,
    lines: Vec<&'a str>,
}

impl<'a> DecisionLog<'a> {
    /// Reject an unclosed fence before exposing any lines.
    pub(crate) fn parse(text: &'a str) -> Result<Self, String> {
        Ok(Self {
            raw: text,
            lines: decision_lines(text)?,
        })
    }

    /// Quoted lines are blank so they still break tables and preserve physical line numbers.
    pub(crate) fn lines(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.lines.iter().copied()
    }

    /// The frozen reader's visible logical occurrences in their original byte order.
    pub(crate) fn legacy_lines(&self) -> impl Iterator<Item = &'a str> {
        pg_worker_core::review_split::legacy_decision_prose(
            decision_segments(self.raw).map(|(line, _)| line),
        )
    }

    /// A frozen adapter can receive raw bytes only when both views agree on table occurrences.
    pub(crate) fn same_authority_tables(&self) -> bool {
        let tables = |line: &&str| line.contains('|');
        let byte_range = |line: &str| line.as_bytes().as_ptr_range();
        self.legacy_lines().filter(tables).map(byte_range).eq(self
            .lines()
            .filter(tables)
            .filter(|line| !line.starts_with("    ") && !line.starts_with('\t'))
            .map(byte_range))
    }

    /// Original bytes for restrictions that must also see quoted or legacy rows.
    pub(crate) fn raw(&self) -> &'a str {
        self.raw
    }

    /// Pair each visible or blanked line with the original segment including its delimiter.
    pub(crate) fn segments(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        self.lines()
            .zip(decision_segments(self.raw).map(|(_, segment)| segment))
    }

    /// Return a storage line with its first logical segment when that segment is visible.
    pub(crate) fn physical_starts(&self) -> impl Iterator<Item = (&'a str, Option<&'a str>)> + '_ {
        let mut logical = self.segments().peekable();
        self.raw.split_inclusive('\n').map(move |physical| {
            let first = logical.next();
            let end = physical.as_bytes().as_ptr_range().end;
            while logical
                .peek()
                .is_some_and(|(_, segment)| segment.as_ptr() < end)
            {
                logical.next();
            }
            (
                physical,
                first.and_then(|(line, segment)| {
                    (!line.is_empty() && std::ptr::eq(segment.as_ptr(), physical.as_ptr()))
                        .then_some(line)
                }),
            )
        })
    }

    /// An approval starts at the physical boundary and its decision cell ends before any logical split.
    pub(crate) fn physical_lines(&self) -> impl Iterator<Item = (&'a str, bool)> + '_ {
        self.physical_starts().map(|(physical, first)| {
            let visible = first.is_some_and(|line| {
                line.len() == physical_body(physical).len()
                    || (row_cells(line).is_some() && line.split('|').nth(4).is_some())
            });
            (physical, visible)
        })
    }

    /// Select only complete, visible physical records from a validated decision document.
    pub(crate) fn visible_physical(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.physical_lines()
            .filter(|(_, visible)| *visible)
            .map(|(segment, _)| physical_body(segment))
    }

    /// Match strict lines to frozen lines by their occurrence in the original document.
    pub(crate) fn shared_lines(&self) -> impl Iterator<Item = &'a str> + '_ {
        let mut legacy = self.legacy_lines().peekable();
        self.lines().filter(move |line| {
            while legacy
                .peek()
                .is_some_and(|item| item.as_ptr() < line.as_ptr())
            {
                legacy.next();
            }
            legacy.peek().is_some_and(|item| std::ptr::eq(*item, *line))
        })
    }

    /// Require both parsers to see the exact LF-delimited occurrence, even for repeated bytes.
    pub(crate) fn shared_physical_lines(&self) -> impl Iterator<Item = (&'a str, bool)> + '_ {
        let mut legacy = self.legacy_lines().peekable();
        self.physical_lines().map(move |(segment, strict)| {
            let line = physical_body(segment);
            while legacy
                .peek()
                .is_some_and(|item| item.as_ptr() < line.as_ptr())
            {
                legacy.next();
            }
            let historical = legacy.peek().is_some_and(|item| std::ptr::eq(*item, line));
            (segment, strict && historical)
        })
    }

    /// Give the frozen field parser strict prose without residual inline fence markers.
    pub(crate) fn adapter_prose(&self) -> String {
        use pg_worker_core::review_split::legacy_decision_prose;
        self.lines()
            .map(|line| {
                legacy_decision_prose(std::iter::once(line))
                    .next()
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// List each retired number and the decision that retired it.
    fn retirements(&self) -> impl Iterator<Item = (u64, &'a str)> + '_ {
        crate::keeper_policy::deploy_hold::retirements(self.lines())
    }

    /// The numeric decisions retired by rows outside fences.
    pub(crate) fn retired(&self) -> BTreeSet<u64> {
        self.retirements().map(|(target, _)| target).collect()
    }

    /// Preserve restrictions from the historical Rust retirement reader's physical lines.
    pub(crate) fn legacy_retired(&self) -> BTreeSet<u64> {
        crate::keeper_policy::deploy_hold::retirements(
            pg_worker_core::review_split::legacy_decision_prose(self.raw.lines()),
        )
        .map(|(target, _)| target)
        .collect()
    }

    /// Apply the frozen parser's logical boundaries as it does for decision row lookup.
    pub(crate) fn legacy_logical_retired(&self) -> BTreeSet<u64> {
        use crate::keeper_policy::deploy_hold::{frozen_retired_ids, retirements};
        retirements(self.legacy_lines())
            .map(|(target, _)| target)
            .chain(frozen_retired_ids(self.legacy_lines()))
            .collect()
    }

    /// An action cannot use a decision retired by either interpretation.
    pub(crate) fn authorization_retired(&self) -> BTreeSet<u64> {
        let mut retired = self.retired();
        retired.extend(self.legacy_retired());
        retired.extend(self.legacy_logical_retired());
        retired.extend(crate::keeper_policy::deploy_hold::frozen_retired_ids(
            self.lines(),
        ));
        retired
    }

    /// Retain physical occurrences for legacy restrictions, with visibility for approval.
    pub(crate) fn physical_unretired<'b>(
        &'b self,
        retired: &'b BTreeSet<u64>,
    ) -> impl Iterator<Item = (&'a str, bool)> + 'b {
        self.physical_lines().filter_map(|(raw, visible)| {
            let line = physical_body(raw);
            let active = row_cells(line)
                .and_then(|(id, _)| id.parse().ok())
                .is_none_or(|id| !retired.contains(&id));
            active.then_some((line, visible))
        })
    }

    /// Omit retired or hidden rows from a previously validated document.
    pub(crate) fn active_physical<'b>(
        &'b self,
        retired: &'b BTreeSet<u64>,
    ) -> impl Iterator<Item = &'a str> + 'b {
        self.physical_unretired(retired)
            .filter_map(|(line, visible)| visible.then_some(line))
    }
}

/// Check a canonical grant identifier against the document's retirement set.
pub(crate) fn is_retired(retired: &BTreeSet<u64>, id: &str) -> bool {
    id.strip_prefix("D-")
        .and_then(|number| number.parse().ok())
        .is_some_and(|number| retired.contains(&number))
}

/// A decision cell can mark its own row inactive without naming a newer ID.
pub(crate) fn self_retired(cell: &str) -> bool {
    let opening = cell
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase();
    ["withdrawn", "superseded", "replaced", "corrected"]
        .iter()
        .any(|word| opening.starts_with(word))
}

/// Resolve home using the same effective environment as the CLI.
pub(crate) fn home(env: &BTreeMap<String, String>) -> std::path::PathBuf {
    crate::env::home_from(|name| env.get(name))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// The server-assigned identity of a decision successfully read back from its ledger.
#[derive(Debug, Deserialize)]
pub(crate) struct Recorded {
    pub id: u64,
    pub seq: u64,
}

/// Publish through the selected authority and verify the exact Keeper row before returning.
pub(crate) fn write<T>(
    home: &Path,
    env: &BTreeMap<String, String>,
    source: Source,
    cells: [&str; 5],
    publish_log: impl FnOnce() -> Result<T, String>,
    recorded: impl FnOnce(Recorded) -> T,
) -> Result<T, String> {
    if source == Source::Log {
        return publish_log();
    }
    let [project, by, text, why, kind] = cells.map(str::trim);
    let (client, profile) =
        login(home, env).map_err(|error| format!("Keeper decision source: {error}"))?;
    read_response(&client, "?head=1", profile, true)?;
    let result: Recorded = client
        .post(
            "v1/decision_rows",
            &json!({
                "project":project,"by":by,"text":text,"why":why,"kind":kind
            }),
        )
        .map_err(|error| format!("Keeper decision source, profile {profile}: {error}"))?;
    if result.id == 0 || result.seq == 0 {
        return Err(format!(
            "Keeper decision source, profile {profile}: invalid decision receipt"
        ));
    }
    let document = read_response(
        &client,
        &format!("?since={}", result.seq - 1),
        profile,
        true,
    )?;
    let expected = finish_row::table_row(result.id, project, &format!("{text} | {by} | {why}"));
    let confirmed = document["rows"].as_array().is_some_and(|rows| {
        rows.iter()
            .filter(|row| {
                row["seq"].as_u64() == Some(result.seq)
                    && row["line"].as_str().is_some_and(|line| {
                        line == expected || (kind == "go" && same_finished_go(line, &expected))
                    })
            })
            .count()
            == 1
    });
    if !confirmed || document["seq"].as_u64().is_none_or(|seq| seq < result.seq) {
        return Err(format!(
            "Keeper decision source, profile {profile}: could not confirm D-{}",
            result.id
        ));
    }
    Ok(recorded(result))
}

/// Confirm a concurrent finish returned the same row apart from its creation time.
fn same_finished_go(actual: &str, expected: &str) -> bool {
    use crate::land::go_statement::publication_cell;
    actual.split('|').count() == expected.split('|').count()
        && actual
            .split('|')
            .zip(expected.split('|'))
            .enumerate()
            .all(|(column, (a, b))| {
                if column == 3 {
                    publication_cell(a.trim()) == publication_cell(b.trim())
                } else {
                    a == b
                }
            })
}

#[cfg(test)]
#[path = "decision_ledger_tests.rs"]
pub(crate) mod tests;
