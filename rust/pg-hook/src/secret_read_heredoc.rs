//! Scan here-document delimiters and executable substitutions.
use std::collections::VecDeque;

pub(super) struct Heredoc {
    pub(super) gate_command: Option<usize>,
    end: String,
    strip_tabs: bool,
    expand: bool,
}

/// Read a here-document delimiter with shell quote removal.
pub(super) fn heredoc(chars: &[char], index: &mut usize) -> Option<Heredoc> {
    let mut at = *index + 1;
    let strip_tabs = chars.get(at) == Some(&'-');
    at += usize::from(strip_tabs);
    while matches!(chars.get(at), Some(' ' | '\t')) {
        at += 1;
    }
    let (mut end, mut quote, mut expand) = (String::new(), None, true);
    let start = at;
    while let Some(&c) = chars.get(at) {
        match (quote, c) {
            (Some(open), c) if open == c => quote = None,
            (None, '\'' | '"') => {
                quote = Some(c);
                expand = false;
            }
            (None | Some('"'), '\\') => {
                at += 1;
                end.push(*chars.get(at)?);
                expand = false;
            }
            (None, ' ' | '\t' | '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')') => break,
            _ => end.push(c),
        }
        at += 1;
    }
    if at == start || quote.is_some() {
        return None;
    }
    *index = at;
    Some(Heredoc {
        gate_command: None,
        end,
        strip_tabs,
        expand,
    })
}

/// Visit only executable substitutions in an expandable here-document body.
fn heredoc_substitutions(body: &[char], commands: &mut Vec<Vec<String>>) {
    let mut at = 0;
    while at < body.len() {
        let c = body[at];
        at += 1;
        let (start, end) = match c {
            '\\' => {
                at += 1;
                continue;
            }
            '`' => (at, '`'),
            '$' if body.get(at) == Some(&'(') => (at + 1, ')'),
            _ => continue,
        };
        at = start;
        let (mut nesting, mut quote) = (1, None);
        while let Some(&c) = body.get(at) {
            match (quote, c) {
                (None, c) if c == end => {
                    nesting -= 1;
                    if nesting == 0 {
                        break;
                    }
                }
                (None, '(') if end == ')' => nesting += 1,
                (Some(open), c) if open == c => quote = None,
                (None, '\'' | '"') => quote = Some(c),
                (None | Some('"'), '\\') => at += 1,
                _ => {}
            }
            at += 1;
        }
        let script: String = body[start..at.min(body.len())].iter().collect();
        commands.push(vec!["sh".into(), "-c".into(), script]);
        at += 1;
    }
}

/// Skip here-document input lines until each delimiter, scanning only expansions.
pub(super) fn skip_heredocs(
    chars: &[char],
    index: &mut usize,
    pending: &mut VecDeque<Heredoc>,
    commands: &mut Vec<Vec<String>>,
    mut classify: impl FnMut(usize, bool),
) {
    while let Some(doc) = pending.pop_front() {
        let body_start = *index;
        let mut body_end = *index;
        while *index < chars.len() {
            let start = *index;
            while *index < chars.len() && chars[*index] != '\n' {
                *index += 1;
            }
            let line = &chars[start..*index];
            *index += usize::from(*index < chars.len());
            let mut content = line.iter().copied().peekable();
            if doc.strip_tabs {
                while content.peek() == Some(&'\t') {
                    content.next();
                }
            }
            if content.eq(doc.end.chars()) {
                break;
            }
            body_end = *index;
        }
        if let Some(command) = doc.gate_command {
            let body = &chars[body_start..body_end];
            let prefix = if doc.strip_tabs {
                &body[body.iter().take_while(|c| **c == '\t').count()..]
            } else {
                body
            };
            classify(command, prefix.starts_with(&['#', '!']));
        }
        if doc.expand {
            let mut substitutions = Vec::new();
            heredoc_substitutions(&chars[body_start..body_end], &mut substitutions);
            let empty = commands.pop().unwrap_or_default();
            debug_assert!(empty.is_empty());
            commands.extend(substitutions);
            commands.push(Vec::new());
        }
    }
}
