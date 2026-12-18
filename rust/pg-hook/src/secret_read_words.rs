//! Find simple shell command words and input redirects without executing the shell.

use std::collections::VecDeque;

#[path = "secret_read_ansi_quote.rs"]
mod ansi_quote;
#[path = "secret_read_case.rs"]
mod case;

struct Heredoc {
    end: String,
    strip_tabs: bool,
    expand: bool,
}

/// Read a here-document delimiter with shell quote removal.
fn heredoc(chars: &[char], index: &mut usize) -> Option<Heredoc> {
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
fn skip_heredocs(
    chars: &[char],
    index: &mut usize,
    pending: &mut VecDeque<Heredoc>,
    commands: &mut Vec<Vec<String>>,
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

/// Split a command into simple commands of words. Operators and substitutions start a new
/// command; a bare `<` is kept as its own word so the redirect target can be checked.
pub fn simple_commands(text: &str) -> Vec<Vec<String>> {
    let mut commands = split_commands(text, None);
    commands.retain(|command| !command.is_empty());
    commands
}

/// Keep shell list boundaries for consumers that track effects between commands.
pub(crate) fn command_steps(text: &str) -> Vec<CommandStep> {
    let mut separators = Vec::new();
    let commands = split_commands(text, Some(&mut separators));
    let mut steps = Vec::with_capacity(commands.len() + separators.len());
    let mut separators = separators.into_iter().peekable();
    for (index, words) in commands.into_iter().enumerate() {
        while separators.peek().is_some_and(|(at, _)| *at == index) {
            steps.push(separators.next().unwrap().1);
        }
        if !words.is_empty() {
            steps.push(CommandStep::Words(words));
        }
    }
    steps
}

pub(crate) enum CommandStep {
    Words(Vec<String>),
    OnSuccess,
    Sequence,
    Pipeline,
    Branch,
}

fn split_commands(
    text: &str,
    mut separators: Option<&mut Vec<(usize, CommandStep)>>,
) -> Vec<Vec<String>> {
    struct Substitution {
        end: char,
        outer_double: bool,
        expanded_word: bool,
    }
    let mut commands: Vec<Vec<String>> = vec![Vec::new()];
    let (mut word, mut in_word) = (String::new(), false);
    let (mut single, mut double, mut escaped) = (false, false, false);
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    let mut pending = VecDeque::new();
    let mut substitutions: Vec<Substitution> = Vec::new();
    let mut cases = case::Cases::default();
    let mut plain_word = true;
    macro_rules! flush {
        () => {
            if in_word {
                cases.word(substitutions.len(), &word, plain_word);
                commands.last_mut().unwrap().push(std::mem::take(&mut word));
            }
            in_word = false;
            plain_word = true;
        };
    }
    macro_rules! boundary {
        () => {{
            flush!();
            if !commands.last().unwrap().is_empty() {
                commands.push(Vec::new());
            }
            cases.boundary();
        }};
    }
    while index < chars.len() {
        let c = chars[index];
        let next = chars.get(index + 1).copied();
        index += 1;
        // A final "esac)" can close the case before the substitution delimiter.
        if c == ')' && !escaped && !single && !double && cases.in_pattern(substitutions.len()) {
            flush!();
        }
        if escaped {
            if c != '\n' {
                word.push(c);
                in_word = true;
                plain_word = false;
            }
            escaped = false;
        } else if single {
            if c == '\'' {
                single = false;
            } else {
                word.push(c);
            }
        } else if c == '\\' {
            escaped = true;
        } else if matches!(c, '(' | ')') && !double && cases.in_pattern(substitutions.len()) {
            boundary!();
            cases.paren(substitutions.len(), c == '(');
        } else if substitutions.last().is_some_and(|frame| frame.end == c) && (c == '`' || !double)
        {
            boundary!();
            commands.last_mut().unwrap().push(")".into());
            commands.push(Vec::new());
            let frame = substitutions.pop().unwrap();
            double = frame.outer_double;
            cases.leave(substitutions.len());
            in_word |= double;
            if frame.expanded_word {
                cases.expanded_word();
                plain_word = false;
            }
        } else if c == '`' || (next == Some('(') && (c == '$' || !double && matches!(c, '<' | '>')))
        {
            boundary!();
            cases.substitution(substitutions.len());
            index += usize::from(c != '`');
            let end = if c == '`' { '`' } else { ')' };
            substitutions.push(Substitution {
                end,
                outer_double: std::mem::take(&mut double),
                expanded_word: true,
            });
            commands.last_mut().unwrap().push("(".into());
            commands.push(Vec::new());
        } else if double {
            if c == '"' {
                double = false;
            } else {
                word.push(c);
            }
        } else if c == '$' && next == Some('\'') {
            index += 1;
            word.push_str(&ansi_quote::consume(&chars, &mut index));
            in_word = true;
            plain_word = false;
        } else if c == '$' && next == Some('"') {
            index += 1;
            double = true;
            in_word = true;
            plain_word = false;
        } else if c == '\'' {
            single = true;
            in_word = true;
            plain_word = false;
        } else if c == '"' {
            double = true;
            in_word = true;
            plain_word = false;
        } else if c == '#' && !in_word {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
        } else if matches!(c, ';' | '&' | '|' | '\n' | '(' | ')')
            || (matches!(c, '{' | '}')
                && !in_word
                && next.is_none_or(|ch| {
                    ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>')
                }))
        {
            if c == '&' && next == Some('>') {
                continue;
            }
            boundary!();
            let case_arm =
                c == ';' && matches!(next, Some(';' | '&')) && cases.next_arm(substitutions.len());
            if case_arm {
                index += 1;
                if next == Some(';') && chars.get(index) == Some(&'&') {
                    index += 1;
                }
            }
            if let Some(separators) = separators.as_deref_mut() {
                let step = match c {
                    '&' if next == Some('&') => {
                        index += 1;
                        Some(CommandStep::OnSuccess)
                    }
                    '|' if next == Some('|') => {
                        index += 1;
                        Some(CommandStep::Branch)
                    }
                    '|' => {
                        index += usize::from(next == Some('&'));
                        Some(CommandStep::Pipeline)
                    }
                    '\n' => Some(CommandStep::Sequence),
                    ';' if !case_arm => Some(CommandStep::Sequence),
                    ';' | '&' | '{' | '}' => Some(CommandStep::Branch),
                    _ => None,
                };
                if let Some(step) = step {
                    separators.push((commands.len() - 1, step));
                }
            }
            if matches!(c, '(' | ')') {
                if c == '(' && !substitutions.is_empty() {
                    substitutions.push(Substitution {
                        end: ')',
                        outer_double: false,
                        expanded_word: false,
                    });
                }
                commands.last_mut().unwrap().push(c.to_string());
                boundary!();
            }
            if c == '\n' {
                skip_heredocs(&chars, &mut index, &mut pending, &mut commands);
            }
        } else if c == '<' && next == Some('<') {
            if chars.get(index + 1) == Some(&'<') {
                flush!();
                commands.last_mut().unwrap().push(">".into());
                index += 2;
            } else if let Some(doc) = heredoc(&chars, &mut index) {
                if word.bytes().all(|byte| byte.is_ascii_digit()) {
                    word.clear();
                    in_word = false;
                }
                flush!();
                pending.push_back(doc);
            }
        } else if c == '<' && next != Some('<') && next != Some('(') {
            flush!();
            commands.last_mut().unwrap().push("<".into());
        } else if c == '>' {
            if word.bytes().all(|byte| byte.is_ascii_digit()) {
                word.clear();
                in_word = false;
            }
            flush!();
            // `>>` is one redirect; `>&N` and `>&-` duplicate or close a descriptor and name no
            // file, so they must neither start a new command nor take the next word as target.
            let mut at = index;
            if chars.get(at) == Some(&'>') {
                at += 1;
            }
            let duplicate = chars.get(at) == Some(&'&')
                && chars
                    .get(at + 1)
                    .is_some_and(|d| d.is_ascii_digit() || *d == '-');
            if chars.get(at) == Some(&'&') {
                at += 1;
            }
            index = at;
            if duplicate {
                while chars
                    .get(index)
                    .is_some_and(|d| d.is_ascii_digit() || *d == '-')
                {
                    index += 1;
                }
            } else {
                commands.last_mut().unwrap().push(">".into());
            }
        } else if c.is_whitespace() {
            flush!();
        } else {
            word.push(c);
            in_word = true;
        }
    }
    if in_word {
        commands.last_mut().unwrap().push(word);
    }
    commands
}

pub(super) fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

pub fn base(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Substitutions parse their own words inside an outer double-quoted string.
    #[test]
    fn quoted_substitutions_keep_independent_command_words() {
        for script in [
            r#"echo "$(printf '%s' 'two words') suffix"; printf done"#,
            r#"echo "`printf '%s' 'two words'` suffix"; printf done"#,
            r#"echo "$(echo "$(printf '%s' 'two words')") suffix"; printf done"#,
        ] {
            let commands = simple_commands(script);
            assert!(
                commands
                    .iter()
                    .any(|words| words == &["printf", "%s", "two words"]),
                "{commands:?}"
            );
            assert_eq!(commands.last().unwrap(), &["printf", "done"], "{script}");
        }
    }

    /// A case pattern closes its arm header while the substitution stays open.
    #[test]
    fn case_patterns_keep_quoted_substitutions_open() {
        for script in [
            r#"echo "$(case x in x) : ;; esac; printf '%s' fixture)"; printf done"#,
            r#"echo "$(case x in (x|y) : ;& z) printf '%s' fixture ;; esac)"; printf done"#,
            r#"echo "$(case x in x) case y in y) : ;; esac ;; esac; printf '%s' fixture)"; printf done"#,
            r#"echo "$(if :; then case x in x) : ;; esac; fi; printf '%s' fixture)"; printf done"#,
        ] {
            let commands = simple_commands(script);
            assert!(
                commands
                    .iter()
                    .any(|words| words == &["printf", "%s", "fixture"]),
                "{commands:?}"
            );
            assert_eq!(commands.last().unwrap(), &["printf", "done"]);
        }
    }

    /// Timed case headers and expanded words preserve subsequent arm boundaries.
    #[test]
    fn timed_and_expanded_case_arm_words() {
        for script in [
            r#"echo "$(time -p case x in x) printf '%s' fixture ;; esac)"; printf done"#,
            r#"echo "$(case z in x) $(printf '')esac ;; z) printf '%s' fixture ;; esac)"; printf done"#,
            r#"echo "$(case z in x) $(printf '') esac ;; z) printf '%s' fixture ;; esac)"; printf done"#,
        ] {
            let commands = simple_commands(script);
            assert!(
                commands
                    .iter()
                    .any(|words| words == &["printf", "%s", "fixture"]),
                "{script}: {commands:?}"
            );
            assert_eq!(commands.last().unwrap(), &["printf", "done"]);
        }
    }
}
