//! Thread-local stand-in for tests that exercise the native writer's turn handling.
use super::Host;
use std::cell::RefCell;

thread_local! {
    static TURN: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

pub(crate) struct StandIns(Option<Vec<String>>);

impl Drop for StandIns {
    fn drop(&mut self) {
        TURN.with(|slot| *slot.borrow_mut() = self.0.take());
    }
}

/// Scope each thread-local stand-in to the fixture that owns it.
pub(super) fn install(turn: Option<Vec<String>>) -> StandIns {
    StandIns(TURN.with(|slot| slot.replace(turn)))
}

pub(super) fn turn() -> Option<Vec<String>> {
    TURN.with(|slot| slot.borrow().clone())
}

pub(super) fn run_turn_stand_in(
    host: &Host,
    argv: &[String],
    session: Option<&str>,
    prompt: &str,
) -> Result<String, String> {
    let mut command = host.command(&argv[0]);
    command
        .args(&argv[1..])
        .current_dir(&host.cwd)
        .env("PLANGRAPH_STAND_IN_SESSION", session.unwrap_or(""))
        .env("PLANGRAPH_STAND_IN_PROMPT", prompt);
    if let Some(directory) = host.record_path.parent() {
        super::session::language_env(host, &mut command, directory);
    }
    let output = command.output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!("turn stand-in failed ({})", output.status));
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("SESSION: ").map(str::to_owned))
        .ok_or_else(|| "turn stand-in printed no SESSION line".into())
}
