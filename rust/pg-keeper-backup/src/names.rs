//! Dump file names: `keeper-schema-seq<SEQ>-<YYYYMMDDTHHMMZ>.dump`; a dump made without the
//! restore test has `.skipped` before `.dump`.

use std::time::{SystemTime, UNIX_EPOCH};

/// D-5796: no restore, import or migration may load keeper state older than this seq.
pub const MIN_SEQ: u64 = 19096;
const PREFIX: &str = "keeper-schema-seq";
const SUFFIX: &str = ".dump";
const SKIPPED: &str = ".skipped";
/// A dump whose restore test failed: never counts toward retention, kept for diagnosis.
pub const UNVERIFIED: &str = ".unverified";

/// `YYYYMMDDTHHMMZ` for a unix time (UTC, civil-from-days).
pub fn stamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60
    )
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn dump_name(seq: u64, unix_secs: u64) -> String {
    format!("{PREFIX}{seq}-{}{SUFFIX}", stamp(unix_secs))
}

/// The name for a dump that had no restore test: [`parse`] rejects it, so no retention,
/// copy or check counts it.
pub fn skipped(name: &str) -> String {
    let stem = name.strip_suffix(SUFFIX).unwrap_or(name);
    format!("{stem}{SKIPPED}{SUFFIX}")
}

/// `(seq, stamp)` of the name of a dump that may count as verified, or `None`.
pub fn parse(name: &str) -> Option<(u64, &str)> {
    parse_stem(name.strip_suffix(SUFFIX)?)
}

/// [`parse`] for every dump a restore test may load, with or without an earlier one.
pub fn parse_any(name: &str) -> Option<(u64, &str)> {
    let stem = name.strip_suffix(SUFFIX)?;
    parse_stem(stem.strip_suffix(SKIPPED).unwrap_or(stem))
}

/// Whether `name` is a full name that a run records with the result `verified`, so that a
/// name cut off in the ledger never counts. Earlier releases gave a dump without a restore
/// test a plain name.
pub fn is_record(verified: &str, name: &str) -> bool {
    match verified {
        "yes" => parse(name).is_some(),
        "skipped" => parse_any(name).is_some(),
        "no" => name
            .strip_suffix(UNVERIFIED)
            .is_some_and(|stem| parse(stem).is_some()),
        _ => false,
    }
}

/// The temporary name under which the dump `file` is written or copied.
pub fn part_name(file: &str) -> String {
    format!(".{file}.part")
}

/// The `mktemp` template of the random part in the temporary name of a copy.
pub const RANDOM: &str = "XXXXXXXXXX";

/// Whether `text` can be what `mktemp` put in the place of [`RANDOM`].
pub fn is_random(text: &str) -> bool {
    text.len() == RANDOM.len() && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The dump of a temporary file of this program: exactly a [`part_name`], or one with a token
/// before `.part`, which is the random part of a copy or the number that an earlier head of
/// this change wrote.
pub fn part_of(name: &str) -> Option<&str> {
    let rest = name.strip_prefix('.')?.strip_suffix(".part")?;
    let token = |t: &str| t.parse::<u32>().is_ok_and(|v| v.to_string() == t) || is_random(t);
    let tokened = rest.rsplit_once('.').filter(|(_, t)| token(t));
    let file = tokened.map_or(rest, |(file, _)| file);
    let (seq, at) = parse(file)?;
    (dump_name(seq, unix_secs(at)?) == file).then_some(file)
}

fn parse_stem(stem: &str) -> Option<(u64, &str)> {
    let (seq, stamp) = stem.strip_prefix(PREFIX)?.split_once('-')?;
    let b = stamp.as_bytes();
    let shape = b.len() == 14
        && b[8] == b'T'
        && b[13] == b'Z'
        && b[..8].iter().chain(&b[9..13]).all(u8::is_ascii_digit);
    if !shape || seq.is_empty() || !seq.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((seq.parse().ok()?, stamp))
}

/// Unix seconds of a `YYYYMMDDTHHMMZ` stamp, or `None` for a date that does not exist.
pub fn unix_secs(text: &str) -> Option<u64> {
    let part = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (part(0..4)?, part(4..6)?, part(6..8)?);
    let (hour, minute) = (part(9..11)?, part(11..13)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let year = year - i64::from(month <= 2);
    let (era, yoe) = (year.div_euclid(400), year.rem_euclid(400));
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let secs = u64::try_from(days * 86_400 + hour * 3_600 + minute * 60).ok()?;
    // February 31 would come back as a date in March.
    (stamp(secs) == text).then_some(secs)
}
