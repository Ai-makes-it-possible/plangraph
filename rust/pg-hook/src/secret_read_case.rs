//! Track case-arm delimiters separately from shell substitutions and command groups.

#[derive(Default)]
pub(super) struct Cases {
    stack: Vec<(usize, Phase)>,
    command_started: bool,
    time_prefix: bool,
}

enum Phase {
    Subject,
    In,
    Pattern { started: bool, groups: usize },
    Body,
}

impl Phase {
    /// Start a pattern list before its optional opening parenthesis.
    fn pattern() -> Self {
        Self::Pattern {
            started: false,
            groups: 0,
        }
    }
}

impl Cases {
    /// Advance a case header on a word at its own command nesting level.
    pub(super) fn word(&mut self, depth: usize, text: &str, plain: bool) {
        let command_start = !self.command_started;
        let time_option = self.time_prefix && plain && matches!(text, "-p" | "--");
        self.time_prefix =
            (command_start && plain && text == "time") || (time_option && text == "-p");
        self.command_started |= !plain
            || !(time_option
                || crate::shell_argv::RESERVED.contains(&text)
                || matches!(text, "time" | "coproc"));
        match self.at(depth) {
            Some(phase @ Phase::Subject) => *phase = Phase::In,
            Some(phase @ Phase::In) if plain && text == "in" => *phase = Phase::pattern(),
            Some(Phase::In) => {}
            Some(Phase::Pattern { started, .. }) if *started || !plain || text != "esac" => {
                *started = true;
            }
            Some(Phase::Pattern { .. }) => {
                self.stack.pop();
            }
            Some(Phase::Body) if plain && command_start && text == "esac" => {
                self.stack.pop();
            }
            Some(Phase::Body) | None if plain && command_start && text == "case" => {
                self.stack.push((depth, Phase::Subject));
            }
            _ => {}
        }
    }

    /// Record a substitution used as a case subject, before entering its own command level.
    pub(super) fn substitution(&mut self, depth: usize) {
        if let Some(phase @ Phase::Subject) = self.at(depth) {
            *phase = Phase::In;
        }
    }

    /// Reset reserved-word recognition at the start of a command.
    pub(super) fn boundary(&mut self) {
        self.command_started = false;
        self.time_prefix = false;
    }

    /// Resume the containing command after reading an expanded shell word.
    pub(super) fn expanded_word(&mut self) {
        self.command_started = true;
    }

    /// Report whether a parenthesis belongs to a case pattern at this level.
    pub(super) fn in_pattern(&mut self, depth: usize) -> bool {
        matches!(self.at(depth), Some(Phase::Pattern { .. }))
    }

    /// Track optional leading parentheses and nested extended-glob parentheses.
    pub(super) fn paren(&mut self, depth: usize, opening: bool) {
        let Some(phase) = self.at(depth) else { return };
        let Phase::Pattern { started, groups } = phase else {
            return;
        };
        if opening {
            *groups += usize::from(*started);
            *started = true;
        } else if *groups == 0 {
            *phase = Phase::Body;
        } else {
            *groups -= 1;
        }
    }

    /// Start a new case arm after a case terminator or fallthrough operator.
    pub(super) fn next_arm(&mut self, depth: usize) -> bool {
        match self.at(depth) {
            Some(phase @ Phase::Body) => {
                *phase = Phase::pattern();
                true
            }
            _ => false,
        }
    }

    /// Discard unfinished cases in a command level that has now closed.
    pub(super) fn leave(&mut self, depth: usize) {
        while self.stack.last().is_some_and(|(level, _)| *level > depth) {
            self.stack.pop();
        }
    }

    /// Borrow the innermost case only when it belongs to the current command level.
    fn at(&mut self, depth: usize) -> Option<&mut Phase> {
        self.stack
            .last_mut()
            .filter(|(level, _)| *level == depth)
            .map(|(_, phase)| phase)
    }
}

#[cfg(test)]
mod tests {
    /// A reserved word following an expanded argument leaves later groups intact.
    #[test]
    fn expanded_arguments_do_not_start_case_headers() {
        let commands = super::super::simple_commands(
            "echo $(printf '') case example in; (printf grouped); printf done",
        );
        assert!(
            commands.windows(3).any(|group| {
                group[0] == ["("] && group[1] == ["printf", "grouped"] && group[2] == [")"]
            }),
            "{commands:?}"
        );
        assert_eq!(commands.last().unwrap(), &["printf", "done"]);
    }

    /// Process substitution stays part of its containing command word.
    #[test]
    fn process_substitutions_do_not_start_case_headers() {
        for operator in ['<', '>'] {
            let script = format!(
                "echo {operator}(printf '') case example in; (printf grouped); printf done"
            );
            let commands = super::super::simple_commands(&script);
            assert!(
                commands.windows(3).any(|group| {
                    group[0] == ["("] && group[1] == ["printf", "grouped"] && group[2] == [")"]
                }),
                "{commands:?}"
            );
            assert_eq!(commands.last().unwrap(), &["printf", "done"]);
        }
    }
}
