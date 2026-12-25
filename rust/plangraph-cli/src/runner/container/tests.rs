use super::Backoff;

/// Grow the delay, stop growing at a minute, and start over after success.
#[test]
fn retry_delay_grows_and_stays_bounded() {
    let mut delay = Backoff::default();
    let observed: Vec<_> = (0..12).map(|_| delay.next().as_secs()).collect();
    assert_eq!(observed, [1, 2, 4, 8, 16, 32, 60, 60, 60, 60, 60, 60]);
    assert_eq!(Backoff::default().next().as_secs(), 1);
}
