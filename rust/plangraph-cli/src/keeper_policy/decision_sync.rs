//! Read md-sync's batch and decision row: which decision-only closes it held, and whether the
//! row itself says that nothing ships.
use serde_json::{json, Value};
use std::{collections::BTreeSet, sync::LazyLock};

/// A move to review that md-sync planned for a decision-only close and left without the close.
pub(super) struct Held {
    /// The position of the move in the batch.
    pub(super) index: usize,
    pub(super) key: String,
    pub(super) decision: String,
}

/// The note md-sync writes on that move is exactly `router D-n: Closes <key>`; a commit token or
/// `(no sha)` after it marks a code item, which stays with the merged-commit route.
pub(super) fn held(ops: &[Value]) -> Vec<Held> {
    ops.iter()
        .enumerate()
        .filter_map(|(index, op)| {
            if op["op"] != "legacy_state" || op["state"] != "in_review" {
                return None;
            }
            let key = op["key"].as_str()?;
            let (decision, closes) = op["note"]
                .as_str()?
                .strip_prefix("router ")?
                .split_once(": ")?;
            let number = decision.strip_prefix("D-")?;
            let closed = ops
                .iter()
                .any(|op| op["op"] == "close_on_decision" && op["key"] == key);
            (!number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
                && closes == format!("Closes {key}")
                && !closed)
                .then(|| Held {
                    index,
                    key: key.to_owned(),
                    decision: decision.to_owned(),
                })
        })
        .collect()
}

/// Keeper numbers the ops of the batch it was sent, which holds added ones: the number of a
/// refusal line would point at another op of the caller's.
pub(super) fn unnumbered(line: &str) -> &str {
    line.strip_prefix("op ")
        .and_then(|rest| rest.split_once(' '))
        .filter(|(number, _)| number.bytes().all(|b| b.is_ascii_digit()))
        .map_or(line, |(_, rest)| rest)
}

/// The reason of a `no deploy needed: <reason>` statement in the decision cell, up to the next
/// `Word:` keyword. The statement starts the cell or a sentence and stands outside quotes.
pub(super) fn reason(cell: &str) -> Option<String> {
    static STATEMENT: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)\bno deploy needed:").unwrap());
    static KEYWORD: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?:^|\s)[A-Za-z-]+:(?:\s|$)").unwrap());
    let stated = STATEMENT
        .find_iter(cell)
        .find(|found| stands_alone(cell, found.start()))?;
    let rest = &cell[stated.end()..];
    let end = KEYWORD.find(rest).map_or(rest.len(), |found| found.start());
    let reason = rest[..end].trim().trim_end_matches(['.', ';', ',']).trim();
    reason
        .chars()
        .any(char::is_alphanumeric)
        .then(|| reason.to_owned())
}

/// A sentence of the row's own: not one inside quotes and not one that another sentence talks about.
fn stands_alone(cell: &str, at: usize) -> bool {
    let (before, after) = cell.split_at(at);
    let odd = |mark| before.matches(mark).count() % 2 == 1;
    let more = |open, close| before.matches(open).count() > before.matches(close).count();
    let quoted = odd('"')
        || odd('`')
        // `“` closes a `„` quotation and otherwise opens one that `”` closes.
        || before.matches('“').count().saturating_sub(before.matches('„').count())
            > before.matches('”').count()
        || more('„', '“')
        || odd('«') != odd('»')
        || odd('‹') != odd('›')
        || single_quoted(before, after, '‘', '’')
        || single_quoted(before, after, '\'', '\'');
    let before = before.trim_end();
    // Closing marks may follow the terminator of the sentence before.
    let ended =
        before.trim_end_matches(['"', '\'', '`', '’', '”', '“', '»', '«', '›', '‹', ')', ']']);
    // The full stop of an abbreviation ends no sentence: what follows it is an example.
    let word = ended
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '.'))
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let short = ["e.g.", "i.e.", "cf.", "vs.", "viz.", "z.b.", "d.h."];
    let stop = ended.ends_with('.') && !short.contains(&word.as_str());
    !quoted
        && (before.is_empty()
            || stop
            || ended.ends_with([';', '!', '?'])
            || before.ends_with("<br>"))
}

/// Single quote marks double as apostrophes, so only a mark at a word's edge opens or closes. A
/// statement after an opening mark counts as quoted while that mark is open, or while the rest of
/// the cell closes a mark that it did not open.
fn single_quoted(before: &str, after: &str, open: char, close: char) -> bool {
    let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let marks = |text: &str| {
        let chars: Vec<char> = text.chars().collect();
        let (mut opened, mut closed) = (0, 0);
        for (index, mark) in chars.iter().enumerate() {
            let previous = index.checked_sub(1).map(|at| chars[at]);
            let next = chars.get(index + 1).copied();
            let starts = previous.is_none_or(|c| c.is_whitespace() || "([{—-".contains(c))
                && next.is_some_and(|c| !c.is_whitespace());
            if *mark == open && (open != close || starts) {
                opened += 1;
            } else if *mark == close && previous.is_some() && !letter(next) {
                closed += 1;
            }
        }
        (opened, closed)
    };
    let (opened, closed) = marks(before);
    // The leading blank keeps a mark at the start of `after` from reading as the start of a text.
    let rest = marks(&format!("x{after}"));
    opened > closed || opened > 0 && rest.1 > rest.0
}

/// An earlier edit of the batch that can carry the item's note.
fn edits(op: &Value, key: &str) -> bool {
    op["op"] == "edit" && op["key"] == key && op["fields"].is_object()
}

/// The notes the batch itself writes for the item before its move: the one the reason is added to,
/// and the one the item holds when the edit that carries the reason runs.
pub(super) fn planned_notes<'a>(
    ops: &'a [Value],
    held: &Held,
) -> (Option<&'a str>, Option<&'a str>) {
    let earlier: Vec<_> = ops[..held.index]
        .iter()
        .filter(|op| edits(op, &held.key))
        .collect();
    let note = |edits: &[&'a Value]| {
        edits
            .iter()
            .rev()
            .find_map(|op| op["fields"]["note"].as_str())
    };
    let before_last = &earlier[..earlier.len().saturating_sub(1)];
    (note(&earlier), note(before_last))
}

/// Put each item's new note before its move and the decision evidence and close after it.
/// The second value holds the positions of the added ops.
pub(super) fn with_close(ops: &[Value], adds: &[(&Held, String)]) -> (Vec<Value>, BTreeSet<usize>) {
    let mut out = Vec::new();
    let mut added = BTreeSet::new();
    for (index, op) in ops.iter().enumerate() {
        let add = adds.iter().find(|(held, _)| held.index == index);
        let Some((held, note)) = add else {
            out.push(op.clone());
            continue;
        };
        // An edit md-sync already planned for the item carries the note; no second edit is needed.
        // The last one, so that no later edit of the batch writes over it.
        match out.iter_mut().rev().find(|op| edits(op, &held.key)) {
            Some(edit) => edit["fields"]["note"] = json!(note),
            None => {
                added.insert(out.len());
                out.push(json!({"op": "edit", "key": held.key, "fields": {"note": note}}));
            }
        }
        out.push(op.clone());
        for op in [
            json!({"op": "add_evidence", "key": held.key, "kind": "decision",
                   "ref": {"id": held.decision}}),
            json!({"op": "close_on_decision", "key": held.key}),
        ] {
            added.insert(out.len());
            out.push(op);
        }
    }
    (out, added)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a sentence of the row itself says that nothing ships.
    #[test]
    fn a_quoted_or_negated_statement_names_no_reason() {
        for cell in [
            "no deploy needed: a setting",
            "Closes: demo:A. No deploy needed: a setting",
            "Closes: demo:A; no deploy needed: a setting",
            "Closes: demo:A. The item's file isn't read. No deploy needed: a setting",
            "Closes: demo:A. Set ‘strict’ and 'loud'. No deploy needed: a setting",
            "Closes: demo:A. He wrote \"Stop.\" No deploy needed: a setting",
            "Closes: demo:A. (See the card.) No deploy needed: a setting",
            "Closes: demo:A. He wrote „Stop.“ No deploy needed: a setting",
            "Closes: demo:A — rule set. no deploy needed: a setting",
            "Closes: demo:A. Set in keeper.json. no deploy needed: a setting",
        ] {
            assert_eq!(reason(cell).as_deref(), Some("a setting"), "{cell}");
        }
        for cell in [
            "Closes: demo:A. Reject claims, e.g. no deploy needed: a setting when code lands",
            "Closes: demo:A. Reject claims, e.g. No deploy needed: a setting when code lands",
            "Closes: demo:A. Some rows say i.e. no deploy needed: a setting",
            "Closes: demo:A. Never write no deploy needed: a setting",
            "Closes: demo:A. The line \"no deploy needed: a setting\" is wrong",
            "Closes: demo:A. He wrote \"Stop. no deploy needed: a setting\"",
            "Closes: demo:A. Do not add `no deploy needed: a setting`",
            "Closes: demo:A. The rule wants: no deploy needed: a setting",
            "Closes: demo:A. He wrote ‘Stop. No deploy needed: a setting’",
            "Closes: demo:A. He wrote 'Stop. No deploy needed: a setting'",
            "Closes: demo:A. ‘The users’ draft. No deploy needed: a setting’",
            "Closes: demo:A. He wrote «Stop. No deploy needed: a setting»",
            "Closes: demo:A. He wrote »Stop. No deploy needed: a setting«",
            "Closes: demo:A. He wrote „Stop. No deploy needed: a setting“",
        ] {
            assert_eq!(reason(cell), None, "{cell}");
        }
    }

    /// Only the op number goes; a line without one stays whole.
    #[test]
    fn a_refusal_line_loses_the_number_of_the_sent_batch() {
        assert_eq!(
            unnumbered("op 4 close_on_decision demo:A: conflict"),
            "close_on_decision demo:A: conflict"
        );
        for line in ["op - validate: conflict", "demo:A: conflict"] {
            assert_eq!(unnumbered(line), line);
        }
    }

    /// The reason joins the last earlier edit; a malformed edit is left for Keeper to refuse.
    #[test]
    fn the_reason_joins_the_last_well_formed_edit() {
        let ops = [
            json!({"op":"edit","key":"demo:A","fields":{"done_criteria":"x"}}),
            json!({"op":"edit","key":"demo:A","fields":{"note":"Models: one"}}),
            json!({"op":"edit","key":"demo:A","fields":"malformed"}),
            json!({"op":"legacy_state","key":"demo:A","state":"in_review",
                   "note":"router D-7: Closes demo:A"}),
        ];
        let held = held(&ops);
        assert_eq!(planned_notes(&ops, &held[0]), (Some("Models: one"), None));
        let (sent, added) = with_close(&ops, &[(&held[0], "Models: one\nreason".into())]);
        assert_eq!(sent[1]["fields"]["note"], "Models: one\nreason");
        assert_eq!(sent[2], ops[2]);
        assert_eq!(added.into_iter().collect::<Vec<_>>(), [4, 5]);
    }
}
