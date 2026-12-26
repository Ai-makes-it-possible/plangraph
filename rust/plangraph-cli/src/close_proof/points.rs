use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PointKind {
    Goal,
    Test,
    Live,
    Merge,
    Ci,
    Review,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Point<'a> {
    pub kind: PointKind,
    pub words: &'a str,
}

const STANDING: [(&str, PointKind); 3] = [
    ("Merged", PointKind::Merge),
    ("CI green", PointKind::Ci),
    ("reviewed outside every writer family", PointKind::Review),
];

/// Split the current done criteria, preserving the words inside each point.
pub fn points(done: &str) -> Vec<Point<'_>> {
    let mut found = Vec::new();
    let mut kind = PointKind::Goal;
    let mut start = 0;
    let mut quoted = false;
    let mut chars = done.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if ch == '`' {
            quoted = !quoted;
        }
        let sentence_end = matches!(ch, '.' | '?' | '!')
            && chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        if !quoted && (ch == ';' || sentence_end) {
            push(&mut found, &mut kind, &done[start..index]);
            start = index + ch.len_utf8();
        }
    }
    push(&mut found, &mut kind, &done[start..]);
    found
}

/// Apply a section marker or recognize the conventional landing, CI and review points.
fn push<'a>(found: &mut Vec<Point<'a>>, kind: &mut PointKind, raw: &'a str) {
    let mut words = raw.trim();
    if let Some(rest) = words.strip_prefix("By test:") {
        *kind = PointKind::Test;
        words = rest.trim();
    } else if let Some(rest) = words.strip_prefix("Live:") {
        *kind = PointKind::Live;
        words = rest.trim();
    }
    if words.is_empty() {
        return;
    }
    let parts: Vec<_> = words.split(',').map(str::trim).collect();
    if parts.iter().all(|part| standing_kind(part).is_some()) {
        found.extend(parts.into_iter().map(|words| Point {
            kind: standing_kind(words).expect("standing point"),
            words,
        }));
    } else {
        found.push(Point { kind: *kind, words });
    }
}

/// Identify built-in requirements without allowing a claim in arbitrary prose.
fn standing_kind(words: &str) -> Option<PointKind> {
    STANDING
        .iter()
        .find_map(|(phrase, kind)| words.eq_ignore_ascii_case(phrase).then_some(*kind))
}
