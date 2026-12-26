//! The review records of this computer and what they say about one head.
use super::judge::{sentences, Votes};
use pg_worker_core::{
    review_split::{unquoted_lines, SeatVerdict},
    review_text,
    run::{chain_record, review_signal},
};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io,
    path::Path,
    sync::LazyLock,
};

/// One completed review seat.
#[derive(Clone, Debug)]
pub(crate) struct Review {
    pub family: String,
    /// One part of a split review: it can refuse, but only the stored approval of the whole counts.
    part: bool,
    /// The answer is a PASS verdict.
    passed: bool,
    /// The answer is a PASS verdict, or a REQUEST_CHANGES verdict that names its findings: one
    /// without a readable finding may hold a HIGH nobody sees.
    decided: bool,
    high: bool,
    answer: String,
}

/// Every review seat per head, and the heads a damaged record names.
#[derive(Default)]
pub(crate) struct Records {
    pub reviews: BTreeMap<String, Vec<Review>>,
    pub damaged: BTreeSet<String>,
    pub native: BTreeMap<String, Vec<chain_record::Record<chain_record::Vote>>>,
}

/// The seat of a record. `None` for another role, an unfinished run, a shadow review, a copy of
/// another host's run and a run without a witnessed family: the declared leg never stands in.
fn review(record: &Value) -> Option<Review> {
    if record["role"] != "review"
        || !review_text::completed_seat(record)
        || record["review_shadow_for"].is_string()
        || review_signal::is_origin_copy(record)
    {
        return None;
    }
    let family = review_text::stated_identity(&record["served_family"])?;
    let answer = review_text::record_answer(record).unwrap_or_default();
    let verdict = review_text::completed_seat_verdict(record, &answer).map(|d| d.verdict());
    let findings: Vec<_> = crate::review::part_report::findings(record)
        .into_iter()
        .filter(|(_, line)| !NO_FINDING.is_match(line))
        .collect();
    let passed = verdict == Some(SeatVerdict::Pass);
    Some(Review {
        family: family.to_owned(),
        part: record["review_group"].is_object(),
        passed,
        decided: passed || verdict == Some(SeatVerdict::RequestChanges) && !findings.is_empty(),
        high: findings.iter().any(|(level, _)| level == "HIGH") || names_high(&answer),
        answer,
    })
}

/// Read every run record once. A missing or unlistable run folder is an unreadable source.
pub(crate) fn read(home: &Path, repository: &str) -> Result<Records, String> {
    let state = home.join(".local/state/plangraph");
    let runs = fs::read_dir(state.join("runs"))
        .map_err(|error| format!("run records: {}", error.kind()))?;
    let mut records = Records::default();
    for run in runs {
        let run = run.map_err(|error| format!("run records: {}", error.kind()))?;
        let path = run.path().join("record.json");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue
            }
            Err(error) => return Err(format!("run records: {}", error.kind())),
        };
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(record) if record.is_object() => {
                if record["run_kind"] == "native-codex" && !review_signal::is_origin_copy(&record) {
                    if let Some(id) = record["run_id"]
                        .as_str()
                        .filter(|id| run.file_name() == *id)
                    {
                        read_native(&mut records, &state, repository, id, &record);
                    }
                }
                let head = record["head_sha"].as_str().unwrap_or_default();
                if let Some(seat) = review(&record) {
                    records
                        .reviews
                        .entry(head.to_owned())
                        .or_default()
                        .push(seat);
                }
            }
            _ => records
                .damaged
                .extend(crate::pull_requests::record_head(&bytes)),
        }
    }
    Ok(records)
}

/// Read the current vote only from its owning run and bind it to the repository and basis.
fn read_native(records: &mut Records, state: &Path, repository: &str, id: &str, writer: &Value) {
    let Some(head) = writer["final_head"]
        .as_str()
        .filter(|head| pg_worker_core::lane_delete::valid_sha(head))
    else {
        return;
    };
    match chain_record::read::<chain_record::Vote>(state, id) {
        Ok(Some(vote))
            if vote.run.repository.eq_ignore_ascii_case(repository)
                && vote.step.exact_head == head
                && vote.step.basis == writer["review_base"] =>
        {
            records.native.entry(head.into()).or_default().push(vote);
        }
        Err(_) => {
            records.damaged.insert(head.into());
        }
        _ => {}
    }
}

/// Use the writer's joined vote only when its reviewed ranges cover every non-merge commit.
pub(super) fn include_native(
    votes: &mut Votes,
    repo: &Path,
    base: &str,
    head: &str,
    native: &[chain_record::Record<chain_record::Vote>],
) -> Result<(), String> {
    let commits = |base, head| {
        super::git::text(
            repo,
            &["rev-list", "--no-merges", &format!("{base}..{head}")],
        )
        .map(|rows| rows.lines().map(str::to_owned).collect::<BTreeSet<_>>())
    };
    for vote in native {
        votes.high |= vote.step.seats.iter().any(|seat| seat.findings.high > 0);
        if votes.counting
            || vote.state != "accepted"
            || !vote.step.waiting.is_empty()
            || vote.step.seats.is_empty()
        {
            continue;
        }
        let required = commits(base, head)?;
        let mut covered = BTreeSet::new();
        for seat in &vote.step.seats {
            if seat.verdict != "ACCEPT"
                || !pg_worker_core::lane_delete::valid_sha(&seat.range.base)
                || !pg_worker_core::lane_delete::valid_sha(&seat.range.head)
                || !super::git::is_ancestor(repo, &seat.range.head, head)?
            {
                covered.clear();
                break;
            }
            covered.extend(commits(&seat.range.base, &seat.range.head)?);
        }
        votes.counting |= !required.is_empty() && required.is_subset(&covered);
    }
    Ok(())
}

/// The votes of the families outside `writers`. `approval` holds the families of the stored
/// approval of the whole head; `canonical` maps a family name to the keeper's name of it.
pub(crate) fn count(
    reviews: &[Review],
    approval: &BTreeSet<String>,
    writers: &BTreeSet<String>,
    canonical: &HashMap<String, String>,
) -> Votes {
    let outside = |family: &str| {
        let family = canonical.get(family).map_or(family, String::as_str);
        !writers.contains(family)
    };
    let approved = approval.iter().any(|family| outside(family));
    let clean = || {
        reviews
            .iter()
            .filter(|seat| outside(&seat.family) && !seat.high && seat.decided)
    };
    Votes {
        counting: approved || clean().any(|seat| !seat.part),
        high: reviews
            .iter()
            .any(|seat| outside(&seat.family) && seat.high),
        sentences: clean()
            .filter(|seat| !seat.part || approved && seat.passed)
            .flat_map(|seat| sentences(&seat.answer))
            .collect(),
    }
}

static HIGH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bHIGH\b").unwrap());
/// What stands right before a `HIGH` that says there is none.
static NONE_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:^|[^A-Za-z0-9_.])(?:0|zero|without|not",
        r"|no(?: (?:new|open|remaining|unresolved|other|further))?",
        r"|(?:no findings?|none|nothing)(?: (?:of|at|rated|rated at))?)",
        r"(?: a| any)?[\s`*_(]*$",
    ))
    .unwrap()
});
/// What stands right after it: `HIGH: none`, `HIGH/MED: 0`, `HIGH-free`.
static NONE_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^[`*_]*(?:-free\b|(?:[-/][A-Za-z]+)*(?: (?:findings?|severity|issues?|count))*",
        r"[\s:=|*_`]*(?:(?:none|zero|n/a)\b|0(?:[\s,;|)\]*_`]|\.(?:\s|$)|$)",
        r"|no(?: findings?)?\s*(?:[.,;|)]|$)))",
    ))
    .unwrap()
});

/// A finding line that only says there is none: `HIGH: none`, `MED findings: 0`, `HIGH-free`, a
/// tally. Anything else after the word makes it a finding, as in `HIGH: none of the callers`.
static NO_FINDING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^(?:HIGH|MED|LOW)[`*_]*(?:-free\b|(?:[-/][A-Za-z]+)*",
        r"(?: (?:findings?|severity|issues?|count))*[\s:=|*_`]*",
        r"(?:none|zero|n/a|0|no(?: (?:findings?|issues?))?)(?: (?:findings?|found))?)",
        r"[\s`*_)\]]*(?:$|[.;](?:\s|$)|(?:[,|/]\s*)?(?:HIGH|MED|LOW|NIT)s?\b)",
    ))
    .unwrap()
});

/// A count of findings right after the word: nothing before it takes that back.
static COUNTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[`*_]*[\s:=|]+[1-9]").unwrap());

/// Whether a review rates something HIGH anywhere outside its quotes: the word, unless the words
/// around it say that there is none.
pub(super) fn names_high(answer: &str) -> bool {
    unquoted_lines(answer).any(|line| {
        HIGH.find_iter(line).any(|word| {
            let (before, after) = (&line[..word.start()], &line[word.end()..]);
            COUNTED.is_match(after) || !NONE_BEFORE.is_match(before) && !NONE_AFTER.is_match(after)
        })
    })
}
