//! Wait for a Cargo lease another process holds, and name the holder, instead of failing a run.
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

/// One real cold build of the workspace fits inside this bound.
pub const LEASE_WAIT: Duration = Duration::from_secs(30 * 60);
const POLL: Duration = Duration::from_millis(500);

/// Retry `acquire` while it reports `WouldBlock`, for at most `bound`. `waiting` hears the holder
/// before every retry and ends the wait by returning an error, for a stopped run. The refusal
/// after the bound names the holder that was still there.
pub fn wait_for_lease<T>(
    target: &Path,
    bound: Duration,
    mut acquire: impl FnMut() -> io::Result<T>,
    mut waiting: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<T> {
    let deadline = Instant::now() + bound;
    loop {
        let busy = match acquire() {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => error,
            outcome => return outcome,
        };
        let holder = crate::disk_runtime::lease_holder(target);
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!(
                    "cargo lease unavailable: {holder} after {} s: {busy}",
                    bound.as_secs()
                ),
            ));
        }
        waiting(&holder)?;
        std::thread::sleep(left.min(POLL));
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
}
