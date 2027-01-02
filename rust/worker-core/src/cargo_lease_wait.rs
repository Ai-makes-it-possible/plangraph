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

/// The bound of a caller that states its own value of `BOUND_ENV`, else `LEASE_WAIT`.
pub fn bound_of(seconds: Option<&str>) -> Duration {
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

/// How a request takes its place while the lease is busy.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Join the line before the first attempt and try only when the turn has come, so no newcomer
    /// passes the waiters that came first.
    Line,
    /// Try again at every poll: a request that can share the lease is not held back by waiters.
    Open,
}

/// Retry `acquire` while it reports `WouldBlock`, for at most `bound`. `waiting` hears the holder
/// before every retry and ends the wait by returning an error, for a stopped run. No attempt
/// follows the deadline. The refusal names the holder that was still there, and after a real wait
/// it starts with `cargo_lease_timeout`. A request in the `Line` takes its place in the line of
/// its target before anything else (`cargo_lease_turn`) and makes no attempt before its turn.
pub fn wait_for_lease<T>(
    target: &Path,
    order: Order,
    bound: Duration,
    mut acquire: impl FnMut() -> io::Result<T>,
    mut waiting: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<T> {
    let deadline = Instant::now() + bound;
    let mut line = (order == Order::Line && !bound.is_zero())
        .then(|| crate::cargo_lease_turn::Turn::join(target));
    loop {
        let attempt = if line.as_mut().is_none_or(|line| line.ready()) {
            acquire()
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        };
        let busy = match attempt {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => error,
            outcome => return outcome,
        };
        let holder = crate::disk_runtime::lease_holder_line(target);
        let behind = line.as_mut().is_some_and(|line| !line.ready());
        let holder = if behind {
            format!("queued behind an earlier request; {holder}")
        } else {
            holder
        };
        let left = deadline.saturating_duration_since(Instant::now());
        if !left.is_zero() {
            waiting(&holder)?;
            match line.as_mut() {
                Some(line) => {
                    line.wait(left.min(POLL));
                }
                None => std::thread::sleep(left.min(POLL)),
            }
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
            Order::Line,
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
        let spent = wait_for_lease(
            &target,
            Order::Line,
            Duration::ZERO,
            || shared(&target),
            |_| Ok(()),
        );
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
        let bound = Duration::from_millis(400);
        let mut held = try_exclusive_lease(&target).unwrap();

        let late = wait_for_lease(
            &target,
            Order::Line,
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
        let refused = wait_for_lease(
            &target,
            Order::Line,
            Duration::ZERO,
            || shared(&target),
            |_| Ok(()),
        );
        let Err(refused) = refused else {
            panic!("no wait, so no lease");
        };
        assert!(!is_spent(&refused.to_string()), "{refused}");
        drop(at_once);
    }

    /// Waiters for one busy target get it in the order they came, although a later one may poll
    /// first after the release.
    #[test]
    fn waiters_get_the_lease_in_the_order_they_came() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("cargo-target");
        for round in 0..3 {
            let held = try_exclusive_lease(&target).unwrap().unwrap();
            let order = std::sync::Mutex::new(Vec::new());
            let joined = AtomicUsize::new(0);
            std::thread::scope(|scope| {
                for name in 0..4 {
                    let (target, order, joined) = (&target, &order, &joined);
                    scope.spawn(move || {
                        let lease = wait_for_lease(
                            target,
                            Order::Line,
                            Duration::from_secs(30),
                            || {
                                try_exclusive_lease(target)?
                                    .ok_or_else(|| io::ErrorKind::WouldBlock.into())
                            },
                            |_| {
                                joined.fetch_max(name + 1, SeqCst);
                                Ok(())
                            },
                        )
                        .unwrap();
                        order.lock().unwrap().push(name);
                        std::thread::sleep(Duration::from_millis(100));
                        drop(lease);
                    });
                    // The next waiter starts only after this one is in the line.
                    while joined.load(SeqCst) <= name {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    std::thread::sleep(Duration::from_millis(100 + 70 * name as u64));
                }
                drop(held);
            });
            assert_eq!(*order.lock().unwrap(), [0, 1, 2, 3], "round {round}");
        }
    }

    /// A shared request is not held back by an exclusive waiter that is already in the line.
    #[test]
    fn a_shared_request_is_not_held_back_by_an_older_exclusive_waiter() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("cargo-target");
        let _shared = try_shared_lease(&target).unwrap().unwrap();
        let waiter = std::thread::spawn({
            let target = target.clone();
            move || {
                wait_for_lease(
                    &target,
                    Order::Line,
                    Duration::from_millis(1500),
                    || {
                        try_exclusive_lease(&target)?
                            .ok_or_else(|| io::ErrorKind::WouldBlock.into())
                    },
                    |_| Ok(()),
                )
                .map(drop)
            }
        });
        std::thread::sleep(Duration::from_millis(700));
        let begun = Instant::now();
        wait_for_lease(
            &target,
            Order::Open,
            Duration::from_secs(5),
            || shared(&target),
            |_| Ok(()),
        )
        .expect("a compatible shared lease is taken at once");
        assert!(begun.elapsed() < Duration::from_millis(200));
        assert!(waiter.join().unwrap().is_err());
    }

    /// A shared request whose first try failed under an exclusive holder is not queued behind an
    /// older exclusive waiter: once it is compatible it takes the lease and the waiter stays out.
    #[test]
    fn a_shared_request_that_first_failed_passes_an_older_exclusive_waiter() {
        use std::sync::{atomic::AtomicBool, atomic::Ordering::SeqCst, mpsc, Arc};
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("cargo-target");
        let holder = try_exclusive_lease(&target).unwrap().unwrap();
        let gate = Arc::new(AtomicBool::new(false));
        let waiter = std::thread::spawn({
            let (target, gate) = (target.clone(), gate.clone());
            move || {
                wait_for_lease(
                    &target,
                    Order::Line,
                    Duration::from_secs(8),
                    || {
                        if !gate.load(SeqCst) {
                            return Err(io::ErrorKind::WouldBlock.into());
                        }
                        try_exclusive_lease(&target)?
                            .ok_or_else(|| io::ErrorKind::WouldBlock.into())
                    },
                    |_| Ok(()),
                )
                .map(drop)
            }
        });
        std::thread::sleep(Duration::from_millis(300));
        let (sent, received) = mpsc::channel();
        let publisher = std::thread::spawn({
            let target = target.clone();
            move || {
                let lease = wait_for_lease(
                    &target,
                    Order::Open,
                    Duration::from_secs(5),
                    || shared(&target),
                    |_| Ok(()),
                )
                .expect("the shared request is served once it is compatible");
                sent.send(lease).unwrap();
            }
        });
        std::thread::sleep(Duration::from_millis(300));
        drop(holder);
        let _shared = received
            .recv_timeout(Duration::from_secs(3))
            .expect("the shared request took the lease before the older exclusive waiter");
        gate.store(true, SeqCst);
        assert!(waiter.join().unwrap().is_err());
        publisher.join().unwrap();
    }
}
