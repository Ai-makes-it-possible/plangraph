//! The few forms of `runs-on` and job `if` that can be resolved without running the workflow.
//! Anything else is unknown, never good.
use std::collections::BTreeMap;

/// The Actions variables of one repository by name; an unset one reads as empty.
pub(super) type Vars = BTreeMap<String, String>;
/// The label sets a `runs-on` can name; a matrix names one per value.
pub(super) type Sets = Vec<Vec<String>>;
/// The literal lists of a job's `strategy.matrix`, each value a label list.
pub(super) type Matrix = BTreeMap<String, Sets>;

/// The inside of a text that is one whole `${{ }}` expression.
pub(super) fn whole(text: &str) -> Option<&str> {
    let inner = text.trim().strip_prefix("${{")?.strip_suffix("}}")?;
    (!inner.contains("${{")).then(|| inner.trim())
}

/// The top-level parts of `text` between `separator`, outside quotes and parentheses.
fn split<'a>(text: &'a str, separator: &str) -> Vec<&'a str> {
    let (mut parts, mut depth, mut quoted, mut from) = (Vec::new(), 0i32, false, 0);
    for (at, c) in text.char_indices() {
        match c {
            '\'' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth -= 1,
            _ => {}
        }
        if !quoted && depth == 0 && at >= from && text[at..].starts_with(separator) {
            parts.push(text[from..at].trim());
            from = at + separator.len();
        }
    }
    parts.push(text[from..].trim());
    parts
}

/// A single-quoted string literal.
fn literal(text: &str) -> Option<&str> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    (!inner.contains('\'')).then_some(inner)
}

/// The value of one variable; GitHub reads variable names without case.
fn var<'a>(vars: &'a Vars, name: &str) -> &'a str {
    vars.get(&name.to_ascii_uppercase())
        .map_or("", String::as_str)
}

/// The name of `vars.NAME` or `matrix.NAME`.
fn name<'a>(text: &'a str, context: &str) -> Option<&'a str> {
    let name = text.strip_prefix(context)?;
    (!name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
    .then_some(name)
}

/// The conjunct without parentheses around all of it.
fn bare(mut text: &str) -> &str {
    while let Some(inner) = text
        .strip_prefix('(')
        .and_then(|text| text.strip_suffix(')'))
    {
        // `(a) && (b)` begins and ends with parentheses that do not belong together.
        let mut depth = 0i32;
        let paired = inner.chars().all(|c| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            depth >= 0
        });
        if !paired {
            break;
        }
        text = inner.trim();
    }
    text
}

/// Whether the text reads the `github` context and no other one; such a conjunct counts as true.
/// A context is a name outside quotes that is no property, function or constant.
fn only_github(text: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let mut reads = false;
    // Every other piece between quotes is outside a string literal.
    for mut code in text.split('\'').step_by(2) {
        while let Some(at) = code.find(word) {
            let (before, rest) = code.split_at(at);
            let (name, after) = rest.split_at(rest.find(|c| !word(c)).unwrap_or(rest.len()));
            code = after;
            if before.trim_end().ends_with('.')
                || after.trim_start().starts_with('(')
                || !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                || ["true", "false", "null"].contains(&name)
            {
                continue;
            }
            if !name.eq_ignore_ascii_case("github") {
                return false;
            }
            reads = true;
        }
    }
    reads
}

/// One conjunct; `None` when it cannot be told.
fn conjunct(text: &str, vars: &Vars) -> Option<bool> {
    let text = bare(text);
    if text == "true" || text == "false" {
        return Some(text == "true");
    }
    if only_github(text) {
        return Some(true);
    }
    if split(text, "||").len() > 1 {
        return None;
    }
    let value = |left: &str| name(left, "vars.").map(|name| var(vars, name));
    if let [left, right] = split(text, "==")[..] {
        // GitHub compares strings without case.
        return Some(value(left)?.eq_ignore_ascii_case(literal(right)?));
    }
    if let [left, right] = split(text, "!=")[..] {
        return literal(right)?
            .is_empty()
            .then_some(!value(left)?.is_empty());
    }
    None
}

/// A conjunction: false when one part is false, unknown when a part cannot be told.
pub(super) fn condition(text: &str, vars: &Vars) -> Option<bool> {
    let text = whole(text).unwrap_or(text).trim();
    if split(text, "||").len() > 1 {
        return only_github(text).then_some(true);
    }
    let parts: Vec<_> = split(text, "&&")
        .into_iter()
        .map(|part| conjunct(part, vars))
        .collect();
    if parts.contains(&Some(false)) {
        return Some(false);
    }
    parts.iter().all(Option::is_some).then_some(true)
}

/// The value of `'label'`, `vars.X`, `fromJSON(vars.X)` or `matrix.X`; empty sets for an
/// unset variable, `None` for any other form.
fn value(text: &str, vars: &Vars, matrix: &Matrix) -> Option<Sets> {
    if let Some(label) = literal(text) {
        return Some(vec![vec![label.to_owned()]]);
    }
    if let Some(name) = name(text, "matrix.") {
        return matrix.get(name).cloned();
    }
    if let Some(name) = name(text, "vars.") {
        let value = var(vars, name);
        return Some(if value.is_empty() {
            Vec::new()
        } else {
            vec![vec![value.to_owned()]]
        });
    }
    let inner = text.strip_prefix("fromJSON(")?.strip_suffix(')')?;
    let text = var(vars, name(inner.trim(), "vars.")?);
    match serde_json::from_str(text).ok()? {
        serde_json::Value::String(label) => Some(vec![vec![label]]),
        serde_json::Value::Array(labels) => labels
            .iter()
            .map(|label| label.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .map(|labels| vec![labels]),
        _ => None,
    }
}

/// The label sets of one `runs-on` text: a literal or one whole expression, also the form
/// `C && A || 'B'`. `None` when it cannot be resolved.
pub(super) fn labels(text: &str, vars: &Vars, matrix: &Matrix) -> Option<Sets> {
    if !text.contains("${{") {
        return Some(vec![vec![text.trim().to_owned()]]);
    }
    let expression = whole(text)?;
    let sets = match split(expression, "||")[..] {
        [one] => value(one, vars, matrix)?,
        [left, otherwise] => {
            let otherwise = vec![literal(otherwise)?.to_owned()];
            let mut parts = split(left, "&&");
            let chosen = parts.pop()?;
            if parts.is_empty() {
                return None;
            }
            match condition(&parts.join(" && "), vars) {
                Some(false) => vec![otherwise],
                // An unset or empty value is falsy, so GitHub takes the other side.
                Some(true) => {
                    let mut sets = value(chosen, vars, matrix)?;
                    for set in sets.iter_mut().filter(|set| **set == [""]) {
                        set.clone_from(&otherwise);
                    }
                    if sets.is_empty() {
                        sets.push(otherwise);
                    }
                    sets
                }
                None => return None,
            }
        }
        _ => return None,
    };
    (!sets.is_empty()).then_some(sets)
}
