//! Command boundaries emitted by the shared shell lexer.

use super::{split_commands, ShellTiming};

/// Split a command into simple commands of words. Operators and substitutions start a new
/// command; a bare `<` is kept as its own word so the redirect target can be checked.
pub fn simple_commands(text: &str) -> Vec<Vec<String>> {
    let mut commands = split_commands(text, None, ShellTiming::External, false);
    commands.retain(|command| !command.is_empty());
    commands
}

/// Keep shell list boundaries for consumers that track effects between commands.
pub fn command_steps(text: &str, timing: ShellTiming) -> Vec<CommandStep> {
    steps(text, timing, false)
}

/// Preserve redirect operators, literal expansions and here-document facts for write checks.
pub(crate) fn policy_steps(text: &str, timing: ShellTiming) -> Vec<CommandStep> {
    steps(text, timing, true)
}

/// Render lexer boundaries and command annotations before their associated words.
fn steps(text: &str, timing: ShellTiming, policy: bool) -> Vec<CommandStep> {
    let mut separators = Vec::new();
    let commands = split_commands(text, Some(&mut separators), timing, policy);
    let mut steps = Vec::with_capacity(commands.len() + separators.len());
    separators.sort_by_key(|(at, _)| *at);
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

/// A simple command or a shell token that affects execution of adjacent commands.
pub enum CommandStep {
    Words(Vec<String>),
    ShellTime(usize),
    OnSuccess,
    Sequence,
    Pipeline,
    Branch,
    HereDoc { shebang: bool },
    ProcessInput,
}
