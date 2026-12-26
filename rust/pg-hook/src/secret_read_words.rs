//! Find simple shell command words and input redirects without executing the shell.

use crate::shell_argv::{ShellTiming, TimingPrefix};
use std::collections::VecDeque;

#[path = "secret_read_ansi_quote.rs"]
mod ansi_quote;
#[path = "secret_read_case.rs"]
mod case;
#[path = "secret_read_heredoc.rs"]
mod heredocs;
#[path = "script_gate_steps.rs"]
mod steps;

use heredocs::{heredoc, skip_heredocs};
pub(crate) use steps::policy_steps;
pub use steps::{command_steps, simple_commands, CommandStep};

pub(crate) const OUTPUT_REDIRECT: &str = "\0>";
pub(crate) const INPUT_REDIRECT: &str = "\0<";

/// Share shell tokenization, with additional annotations for the write policy consumer.
fn split_commands(
    text: &str,
    mut separators: Option<&mut Vec<(usize, CommandStep)>>,
    shell_timing: ShellTiming,
    policy: bool,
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
    let mut timing = TimingPrefix::default();
    macro_rules! flush {
        ($boundary:expr) => {
            if in_word && timing.word(&word, plain_word, shell_timing) {
                if let Some(separators) = separators.as_deref_mut() {
                    let end = commands.last().unwrap().len() + 1;
                    separators.push((commands.len() - 1, CommandStep::ShellTime(end)));
                }
            }
            if $boundary {
                timing = TimingPrefix::default();
            }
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
            flush!(true);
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
            flush!(false);
        }
        if escaped {
            if c != '\n' {
                if policy && matches!(c, '$' | '~') {
                    word.push('\0');
                }
                word.push(c);
                in_word = true;
                plain_word = false;
            }
            escaped = false;
        } else if single {
            if c == '\'' {
                single = false;
            } else {
                if policy && matches!(c, '$' | '~') {
                    word.push('\0');
                }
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
            if policy && c == '<' {
                if let Some(separators) = separators.as_deref_mut() {
                    separators.push((commands.len() - 1, CommandStep::ProcessInput));
                }
            }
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
                if policy && c == '~' {
                    word.push('\0');
                }
                word.push(c);
            }
        } else if c == '$' && next == Some('\'') {
            index += 1;
            for ch in ansi_quote::consume(&chars, &mut index).chars() {
                if policy && matches!(ch, '$' | '~') {
                    word.push('\0');
                }
                word.push(ch);
            }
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
                skip_heredocs(
                    &chars,
                    &mut index,
                    &mut pending,
                    &mut commands,
                    |at, shebang| {
                        if let Some(separators) = separators.as_deref_mut() {
                            separators.push((at, CommandStep::HereDoc { shebang }));
                        }
                    },
                );
            }
        } else if c == '<' && next == Some('<') {
            if chars.get(index + 1) == Some(&'<') {
                flush!(false);
                if !policy {
                    commands.last_mut().unwrap().push(">".into());
                }
                index += 2;
            } else if let Some(mut doc) = heredoc(&chars, &mut index) {
                if word.bytes().all(|byte| byte.is_ascii_digit()) {
                    word.clear();
                    in_word = false;
                }
                flush!(false);
                doc.gate_command = policy.then(|| commands.len() - 1);
                pending.push_back(doc);
            }
        } else if c == '<' && next != Some('<') && next != Some('(') {
            flush!(false);
            commands
                .last_mut()
                .unwrap()
                .push(if policy { INPUT_REDIRECT } else { "<" }.into());
        } else if c == '>' {
            if word.bytes().all(|byte| byte.is_ascii_digit()) {
                word.clear();
                in_word = false;
            }
            flush!(false);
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
                commands
                    .last_mut()
                    .unwrap()
                    .push(if policy { OUTPUT_REDIRECT } else { ">" }.into());
            }
        } else if c.is_whitespace() {
            flush!(false);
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

/// Recognize a scalar shell variable assignment.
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
