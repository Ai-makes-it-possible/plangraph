//! Thread-local stand-ins for one test that drives the real `Actions` against a fake writer
//! turn and review seat. Nothing is installed by default, so other tests use the real path.
use super::Host;
use serde_json::Value;
use std::cell::RefCell;

thread_local! {
    static TURN: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    static REVIEW: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    static MISSING_DENY: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub(crate) struct StandIns(Option<Vec<String>>, Option<Vec<String>>);

impl Drop for StandIns {
    fn drop(&mut self) {
        TURN.with(|slot| *slot.borrow_mut() = self.0.take());
        REVIEW.with(|slot| *slot.borrow_mut() = self.1.take());
    }
}

/// Scope each thread-local stand-in to the fixture that owns it.
pub(super) fn install(turn: Option<Vec<String>>, review: Option<Vec<String>>) -> StandIns {
    StandIns(
        TURN.with(|slot| slot.replace(turn)),
        REVIEW.with(|slot| slot.replace(review)),
    )
}

pub(super) fn turn() -> Option<Vec<String>> {
    TURN.with(|slot| slot.borrow().clone())
}

pub(super) fn review() -> Option<Vec<String>> {
    REVIEW.with(|slot| slot.borrow().clone())
}

/// Plant a removed deny in the resolved launch for a single production-path fixture.
pub(super) fn without_deny<T>(path: &std::path::Path, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<String>);
    impl Drop for Restore {
        fn drop(&mut self) {
            MISSING_DENY.with(|rule| rule.replace(self.0.take()));
        }
    }
    let rule = format!(",{}=\"none\"", serde_json::to_string(path).unwrap());
    let _restore = Restore(MISSING_DENY.with(|slot| slot.replace(Some(rule))));
    f()
}

/// Remove only the selected fixture rule from the commands the preflight received.
pub(super) fn fixture_rules(rules: Vec<String>) -> Vec<String> {
    MISSING_DENY.with(|slot| match slot.borrow().as_ref() {
        Some(rule) => rules.into_iter().map(|arg| arg.replace(rule, "")).collect(),
        None => rules,
    })
}

pub(super) fn run_turn_stand_in(
    host: &Host,
    argv: &[String],
    session: Option<&str>,
) -> Result<String, String> {
    let mut command = host.command(&argv[0]);
    command
        .args(&argv[1..])
        .current_dir(&host.cwd)
        .env("PLANGRAPH_STAND_IN_SESSION", session.unwrap_or(""));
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

pub(super) fn run_review_stand_in(
    host: &Host,
    argv: &[String],
    head: &str,
) -> Result<Value, String> {
    let mut command = host.command(&argv[0]);
    command
        .args(&argv[1..])
        .current_dir(&host.cwd)
        .env("PLANGRAPH_STAND_IN_REVIEW_HEAD", head);
    let output = command.output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!("review stand-in failed ({})", output.status));
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .ok_or_else(|| "review stand-in printed no JSON".into())
}
