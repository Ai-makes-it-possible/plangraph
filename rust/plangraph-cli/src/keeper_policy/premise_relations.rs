//! The clauses of a decision that say it brought an item into the plan: `Defines-Item:`,
//! `Orders-Item:` and the `GO-KEYS [...]` list of a GO row. They name exact `project:ID` keys
//! and acknowledge only those names; every other mention in the same row keeps its effect.
use crate::land::{go_key_scope, go_ruling};
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

/// A key list ends at `;`, at a full stop or with the cell. Anything else after the last key
/// may change what the clause says, so such a clause acknowledges nothing. The space after a
/// full stop is left for the next clause.
const RELATION: &str = r"(?:^|[\s;])(?:Defines|Orders)-Item:[ \t]*(?P<keys>@K(?:[ \t]*,[ \t]*@K)*)[ \t]*(?:;|(?P<stop>\.)|$)";
const GO_KEYS: &str = r"(?:^|[^\w-])GO-KEYS\s+\[(?P<keys>[^\]]*)\]";
const KEY_PATTERN: &str = r"[a-z0-9][a-z0-9._-]*:[A-Za-z0-9](?:[\w.-]*[\w-])?";

static CLAUSES: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [RELATION, GO_KEYS]
        .map(|form| Regex::new(&form.replace("@K", KEY_PATTERN)).expect("fixed relation pattern"))
});

/// Quoted text is an example of a clause, not a clause. A code span ends at a run of as many
/// backticks as opened it; a span or a quotation that stays open quotes the rest of the cell.
fn quoted(before: &str) -> bool {
    let (mut code, mut marks, mut run) = (0, Vec::new(), 0);
    for c in before.chars().chain([' ']) {
        if c == '`' {
            run += 1;
            continue;
        }
        if run > 0 {
            if code == 0 {
                code = run;
            } else if code == run {
                code = 0;
            }
            run = 0;
        }
        if code > 0 {
            continue;
        }
        match c {
            // A closing mark ends only the quotation that waits for it.
            '"' | '“' | '”' | '»' if marks.last() == Some(&c) => _ = marks.pop(),
            '"' => marks.push('"'),
            '“' => marks.push('”'),
            '„' => marks.push('“'),
            '«' => marks.push('»'),
            _ => {}
        }
    }
    code > 0 || !marks.is_empty()
}

/// The part of the cell whose `GO-KEYS` block names `key` in an affirmative GO ruling.
fn go_scope(cell: &str, key: &str) -> Option<Range<usize>> {
    let words: Vec<&str> = cell.split_whitespace().collect();
    if words.join(" ").contains("NO GO") {
        return None;
    }
    let trimmed = cell.trim_start();
    let statement = go_ruling(trimmed.trim_end()).1?;
    go_key_scope(statement)?.iter().find(|name| *name == key)?;
    // The statement is a slice of the cell.
    let start = statement.as_ptr() as usize - cell.as_ptr() as usize;
    Some(start..start + statement.len())
}

/// The places where a clause names `key`.
fn named(cell: &str, key: &str) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    let go = go_scope(cell, key);
    for (index, clause) in CLAUSES.iter().enumerate() {
        let mut from = 0;
        // The `;` that ends one clause may start the next, so the search resumes after the keys.
        while let Some(found) = clause.captures_at(cell, from) {
            let Some(keys) = found.name("keys") else {
                break;
            };
            from = keys.end();
            if quoted(&cell[..keys.start()]) {
                continue;
            }
            if index == 1 && !go.as_ref().is_some_and(|go| go.contains(&keys.start())) {
                continue;
            }
            let open_end = found.name("stop").is_some_and(|stop| {
                !cell[stop.end()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
            });
            if open_end {
                continue;
            }
            let mut at = keys.start();
            for part in keys.as_str().split(',') {
                let name = part.trim();
                if name == key {
                    let start = at + part.len() - part.trim_start().len();
                    spans.push(start..start + name.len());
                }
                at += part.len() + 1;
            }
        }
    }
    spans
}

/// The cell without the names of `key` that its clauses acknowledge; `None` when it has none.
pub(crate) fn without_relations(cell: &str, key: &str) -> Option<String> {
    let spans = named(cell, key);
    if spans.is_empty() {
        return None;
    }
    let mut text = cell.to_owned();
    for span in spans {
        let blank = " ".repeat(span.len());
        text.replace_range(span, &blank);
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::without_relations;

    const KEY: &str = "demo:LAMPS";

    fn left(cell: &str) -> usize {
        without_relations(cell, KEY)
            .as_deref()
            .unwrap_or(cell)
            .matches(KEY)
            .count()
    }

    #[test]
    fn a_well_formed_clause_acknowledges_the_exact_key_only() {
        for cell in [
            "Orders-Item: demo:LAMPS",
            " Defines-Item: demo:LAMPS. Build it.",
            "Orders-Item: demo:OTHER, demo:LAMPS; tonight",
            "GO #3 merged GO-KEYS [demo:LAMPS,demo:OTHER] done",
            " (18:30Z, date -u) GO #3 GO-KEYS [demo:LAMPS] ",
            "RULINGS (1) paint later (2) GO #3 GO-KEYS [demo:LAMPS]",
            "Orders-Item: demo:OTHER. Orders-Item: demo:LAMPS.",
            "as `the form` says, Orders-Item: demo:LAMPS",
            "GO #3 merged;GO-KEYS [demo:LAMPS]",
            "(18:30Z,  date  -u) GO #3 GO-KEYS\n[demo:LAMPS]",
            "Orders-Item: demo:OTHER;Orders-Item: demo:LAMPS",
            "a \" » \" mark, Orders-Item: demo:LAMPS",
        ] {
            assert_eq!(left(cell), 0, "{cell}");
        }
        assert_eq!(left("Orders-Item: demo:LAMPS; demo:LAMPS is now red"), 1);
        let longer = "Orders-Item: demo:LAMPS-TWO. demo:LAMPS stops.";
        assert_eq!(without_relations(longer, KEY), None);
    }

    #[test]
    fn a_malformed_or_quoted_clause_acknowledges_nothing() {
        for cell in [
            "Orders-Item: demo:LAMPS now without paint",
            "Orders-Item: demo:LAMPS,",
            "Orders-Item demo:LAMPS",
            "Pre-Orders-Item: demo:LAMPS",
            "Orders-Item: else:LAMPS and demo:LAMPS",
            "Orders-Item: demo:LAMPS-TWO, demo:LAMPS and more",
            "write `Orders-Item: demo:LAMPS` for demo:LAMPS",
            "the form \"Defines-Item: demo:LAMPS\" is new",
            "GO-KEYS [demo:LAMPS",
            "NO GO GO-KEYS [demo:LAMPS]",
            "GO withheld? see GO-KEYS [demo:LAMPS]x",
            "HOLD #3 GO-KEYS [demo:LAMPS]",
            "the list GO-KEYS [demo:LAMPS] is wrong",
            "GO #3 GO-KEYS [demo:OTHER]; later GO-KEYS [demo:LAMPS]",
            "RULINGS (1) GO #3 (2) hold GO-KEYS [demo:LAMPS]",
            "write ``Orders-Item: demo:LAMPS`` for that",
            "a span ``with ` inside, Orders-Item: demo:LAMPS",
            "the form „Defines-Item: demo:LAMPS“ is new",
            "Orders-Item: demo:OTHER.Orders-Item: demo:LAMPS",
            "The example says \"the » marker means Orders-Item: demo:LAMPS; leave it alone\".",
            "the form “a » then Orders-Item: demo:LAMPS; here”",
            "GO #3 \"GO-KEYS [demo:LAMPS] \" is the form",
            "GO #3 GO-KEYS [demo:LAMPS] but NO  GO yet",
        ] {
            assert_eq!(without_relations(cell, KEY), None, "{cell}");
        }
    }
}
