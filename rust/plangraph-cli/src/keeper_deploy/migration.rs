//! Verify native startup after the protected Keeper migration.
use super::startup;
use std::time::{Duration, Instant};

const MIGRATION_START_LIMIT: Duration = Duration::from_secs(180);

/// Verify the new invocation's native startup signal after the protected migration.
#[cfg(unix)]
pub fn verify_migration_startup() -> Result<(), String> {
    wait_for_migration_start(
        Instant::now,
        startup::invocation,
        startup::verify,
        std::thread::sleep,
    )
}

/// Observe the original invocation and its startup record within one deadline.
#[cfg(unix)]
fn wait_for_migration_start(
    now: impl Fn() -> Instant,
    invocation: impl Fn(Duration) -> Result<Option<String>, String>,
    verify: impl Fn(&str, Instant) -> Result<(), String>,
    pause: impl Fn(Duration),
) -> Result<(), String> {
    let deadline = now() + MIGRATION_START_LIMIT;
    let started = invocation(MIGRATION_START_LIMIT)?
        .ok_or("Keeper migration startup did not report an invocation")?;
    loop {
        match verify(&started, deadline) {
            Ok(()) => return Ok(()),
            Err(reason) if now() >= deadline => return Err(reason),
            Err(_) => {
                if invocation(deadline.saturating_duration_since(now()))?.as_deref()
                    != Some(started.as_str())
                {
                    return Err("Keeper invocation changed before migration startup smoke".into());
                }
                pause(Duration::from_millis(200).min(deadline.saturating_duration_since(now())));
            }
        }
    }
}

#[cfg(all(test, unix))]
mod migration_startup_tests {
    use super::*;
    use std::cell::Cell;

    /// Accept a native startup record once a simulated minute has elapsed.
    #[test]
    fn migration_wait_accepts_startup_after_sixty_seconds() {
        let started = Instant::now();
        let elapsed = Cell::new(Duration::ZERO);
        let result = wait_for_migration_start(
            || started + elapsed.get(),
            |_| Ok(Some("fixture-invocation".into())),
            |invocation, _| {
                assert_eq!(invocation, "fixture-invocation");
                if elapsed.get() >= Duration::from_secs(60) {
                    Ok(())
                } else {
                    Err("startup record pending".into())
                }
            },
            |delay| elapsed.set(elapsed.get() + delay),
        );
        assert_eq!(result, Ok(()));
        assert_eq!(elapsed.get(), Duration::from_secs(60));
    }
}
