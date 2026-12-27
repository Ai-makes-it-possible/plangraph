//! Wait for a Cargo lease another process holds, and name the holder, instead of failing a run.
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

/// One real cold build of the workspace fits inside this bound.
pub const LEASE_WAIT: Duration = Duration::from_secs(30 * 60);
/// A caller shortens the wait of its child process with this; `0` allows no wait at all.
pub const BOUND_ENV: &str = "PLANGRAPH_CARGO_LEASE_WAIT_SECS";
/// The first word of a wait that used up its bound: a result of its own, never a preparation error.
const SPENT: &str = "cargo_lease_timeout";
const POLL: Duration = Duration::from_millis(500);

/// The bound of this process: `LEASE_WAIT`, or less when its caller set `BOUND_ENV`.
pub fn bound() -> Duration {
    bound_of(std::env::var(BOUND_ENV).ok().as_deref())
}

fn bound_of(seconds: Option<&str>) -> Duration {
    seconds
        .and_then(|seconds| seconds.parse().ok())
        .map_or(LEASE_WAIT, |seconds| {
            Duration::from_secs(seconds).min(LEASE_WAIT)
        })
}

/// Whether `failure` carries a wait that used up its bound.
pub fn is_spent(failure: &str) -> bool {
    failure.contains(&format!("{SPENT}: cargo lease unavailable"))
}

/// The common wait message, attributed to the command whose launch is pending.
pub fn waiting_message(waiter: &str, holder: &str) -> String {
    format!("{waiter} waits for a Cargo lease: {holder}")
}

/// Retry `acquire` while it reports `WouldBlock`, for at most `bound`. `waiting` hears the holder
/// before every retry and ends the wait by returning an error, for a stopped run. No attempt
/// follows the deadline. The refusal names the holder that was still there, and after a real wait
/// it starts with `cargo_lease_timeout`.
pub fn wait_for_lease<T>(
    target: &Path,
    bound: Duration,
    acquire: impl FnMut() -> io::Result<T>,
    waiting: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<T> {
    wait_for_lease_describing(
        bound,
        acquire,
        || crate::disk_runtime::lease_holder(target),
        waiting,
    )
}

/// Wait with the same retry and refusal policy when the caller has its own holder details.
pub fn wait_for_lease_describing<T>(
    bound: Duration,
    mut acquire: impl FnMut() -> io::Result<T>,
    mut describe: impl FnMut() -> String,
    mut waiting: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<T> {
    let deadline = Instant::now() + bound;
    loop {
        let busy = match acquire() {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => error,
            outcome => return outcome,
        };
        let holder = describe();
        let left = deadline.saturating_duration_since(Instant::now());
        if !left.is_zero() {
            waiting(&holder)?;
            std::thread::sleep(left.min(POLL));
        }
        if Instant::now() >= deadline {
            let typed = if bound.is_zero() {
                String::new()
            } else {
                format!("{SPENT}: ")
            };
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!(
                    "{typed}cargo lease unavailable: {holder} after {} s: {busy}",
                    bound.as_secs()
                ),
            ));
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::cargo_cache::{try_exclusive_lease, try_shared_lease};

    fn shared(target: &Path) -> io::Result<crate::cargo_cache::ExclusiveLease> {
        try_shared_lease(target)?.ok_or_else(|| io::ErrorKind::WouldBlock.into())
    }

    #[test]
    fn a_caller_only_shortens_the_wait() {
        assert_eq!(bound_of(None), LEASE_WAIT);
        assert_eq!(bound_of(Some("1")), Duration::from_secs(1));
        assert_eq!(bound_of(Some("999999")), LEASE_WAIT);
        assert_eq!(bound_of(Some("soon")), LEASE_WAIT);
    }

    #[test]
    fn a_held_lease_is_waited_for_and_a_spent_bound_names_the_live_holder() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("cargo-target");
        let own = format!("holder pid {}", std::process::id());

        let mut held = try_exclusive_lease(&target).unwrap();
        let mut seen = Vec::new();
        wait_for_lease(
            &target,
            Duration::from_secs(30),
            || shared(&target),
            |holder| {
                seen.push(holder.to_owned());
                held = None;
                Ok(())
            },
        )
        .expect("the run goes on when the place is free");
        assert_eq!(seen.len(), 1);
        assert!(seen[0].contains(&own), "{seen:?}");

        let _held = try_exclusive_lease(&target).unwrap().unwrap();
        let spent = wait_for_lease(&target, Duration::ZERO, || shared(&target), |_| Ok(()));
        let Err(refusal) = spent else {
            panic!("the bound stays");
        };
        let refusal = refusal.to_string();
        assert!(
            refusal.starts_with("cargo lease unavailable: "),
            "{refusal}"
        );
        assert!(refusal.contains(&own), "{refusal}");
    }

    /// A holder that leaves after the deadline is not taken: the wait ends at its stated bound,
    /// with a result of its own.
    #[test]
    fn a_lease_freed_after_the_deadline_is_not_taken_and_the_timeout_is_typed() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("cargo-target");
        let bound = Duration::from_millis(50);
        let mut held = try_exclusive_lease(&target).unwrap();

        let late = wait_for_lease(
            &target,
            bound,
            || shared(&target),
            |_| {
                std::thread::sleep(bound * 2);
                held = None;
                Ok(())
            },
        );

        let Err(refusal) = late else {
            panic!("taken after the deadline");
        };
        assert!(is_spent(&refusal.to_string()), "{refusal}");
        assert!(held.is_none());
        let at_once = try_exclusive_lease(&target).unwrap().unwrap();
        let refused = wait_for_lease(&target, Duration::ZERO, || shared(&target), |_| Ok(()));
        let Err(refused) = refused else {
            panic!("no wait, so no lease");
        };
        assert!(!is_spent(&refused.to_string()), "{refused}");
        drop(at_once);
    }
}
