use super::*;
use serde_json::json;

/// Give the collector four computers, each with four disks and six measured numbers.
fn fleet() -> Value {
    json!({"hosts":(0..4).map(|host| json!({
        "host":format!("computer-{host}"), "last_contact_at":"2026-01-01T00:00:00Z",
        "resources":{"cores":{"used":1.2},"memory_gb":{"used":25.2}},
        "disks":(0..4).map(|disk| json!({"name":format!("disk-{disk}"),"used_gb":100.1})).collect::<Vec<_>>()
    })).collect::<Vec<_>>()})
}

#[test]
fn resource_history_keeps_the_full_week_and_thins_earlier_frames() {
    let now = 100 * DAY;
    let fleet = fleet();
    let frames = (0..9 * DAY / SLOT)
        .map(|n| Frame::capture(now - n * SLOT, &fleet))
        .collect();
    let retained = retained(frames, now);
    assert_eq!(
        retained.iter().filter(|f| f.at >= now - 7 * DAY).count(),
        2017
    );
    let older: Vec<_> = retained.iter().filter(|f| f.at < now - 7 * DAY).collect();
    assert_eq!(older.len(), 48);
    assert!(older
        .windows(2)
        .all(|pair| pair[0].at / HOUR != pair[1].at / HOUR));
    assert!(encode(retained).unwrap().len() <= STORE_LIMIT as usize);
}

#[test]
fn resource_history_excludes_unreached_hosts_even_when_old_values_exist() {
    let mut fleet = fleet();
    fleet["hosts"][0]["last_contact_at"] = Value::Null;
    let frame = Frame::capture(DAY, &fleet);
    assert!(!frame.hosts.contains_key("computer-0"));
    assert_eq!(frame.hosts["computer-1"].disks["disk-2"], 100.1);
}

#[test]
fn resource_history_serializes_two_writers_and_ignores_an_interrupted_replacement() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(FILE);
    record(&path, Frame::capture(DAY, &fleet())).unwrap();
    let interrupted = root.path().join(".resource-history.json-0123456789abcdef");
    std::fs::write(&interrupted, b"[{").unwrap();
    std::thread::scope(|scope| {
        let one = scope.spawn(|| record(&path, Frame::capture(DAY + SLOT, &fleet())).unwrap());
        let two = scope.spawn(|| record(&path, Frame::capture(DAY + SLOT, &fleet())).unwrap());
        one.join().unwrap();
        two.join().unwrap();
    });
    assert!(!interrupted.exists());
    let frames = read(&path).unwrap();
    assert_eq!(
        frames.iter().map(|f| f.at).collect::<Vec<_>>(),
        [DAY, DAY + SLOT, DAY + SLOT]
    );
}

#[test]
fn resource_history_byte_cap_keeps_the_most_recent_frame() {
    let mut frame = Frame::capture(DAY, &fleet());
    let host = frame.hosts.values().next().unwrap().clone();
    frame.hosts.insert("a".repeat(STORE_LIMIT as usize), host);
    let recent = Frame::capture(DAY + SLOT, &fleet());
    let bytes = encode(vec![frame, recent]).unwrap();
    assert!(bytes.len() < STORE_LIMIT as usize);
    let frames: Vec<Frame> = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].at, DAY + SLOT);
}

#[test]
fn resource_history_counts_writers_only_where_the_agents_were_read() {
    let agent = |role: &str, state: &str| json!({"role":role,"state":state});
    let host = |name: &str, readable: bool, failed: Value, agents: Value| {
        json!({"host":name,"last_contact_at":"seen","readable":readable,
            "failed_sources":failed,"agents":agents})
    };
    let fleet = json!({"hosts":[
        host("busy", true, json!([{"source":"runs","reason":"invalid"}]), json!([
            agent("implement", "running"), agent("fix", "waiting"), agent("implement", "blocked"),
            agent("implement", "queued"), agent("implement", "unknown"),
            agent("review", "running"), {"state":"running","role":null}
        ])),
        host("idle", true, json!([]), json!([])),
        host("processes_denied", true, json!([{"source":"processes","reason":"denied"}]), json!([])),
        host("unread", false, json!([]), json!([])),
        host("blind", true, json!([{"source":"runs","reason":"denied"}]), json!([])),
    ]});
    let frame = Frame::capture(DAY, &fleet);
    let writers = |name: &str| frame.hosts[name].writers;
    assert_eq!(writers("busy"), Some(3));
    assert_eq!(writers("idle"), Some(0));
    assert_eq!(writers("processes_denied"), None);
    assert_eq!(writers("unread"), None);
    assert_eq!(writers("blind"), None);
    // Frames stored before the count existed stay readable, with no count.
    let old: Frame =
        serde_json::from_str(r#"{"at":1,"hosts":{"a":{"cpu":null,"memory":null,"disks":{}}}}"#)
            .unwrap();
    assert_eq!(old.hosts["a"].writers, None);
}

/// The median ignores a spike and observations outside the trailing seven days.
#[test]
fn disk_forecast_uses_a_robust_daily_growth_rate() {
    use super::{disk_forecast, DiskForecast, DAY};
    let now = 20 * DAY;
    let points = [
        (-8, 900.),
        (-6, 10.),
        (-5, 12.),
        (-4, 14.),
        (-3, 45.),
        (-2, 18.),
        (-1, 20.),
        (0, 22.),
        (1, 900.),
    ];
    assert_eq!(
        disk_forecast(
            now,
            Some(11.),
            points.map(|(day, used)| (now + day * DAY, used))
        ),
        DiskForecast::Date(now + 5 * DAY + DAY / 2)
    );
}

/// Short coverage, shrinking disks and distant limits give different outcomes.
#[test]
fn disk_forecast_distinguishes_limit_and_no_date_outcomes() {
    use super::{disk_forecast, DiskForecast, DAY};
    let now = 20 * DAY;
    let falling = [(now - 3 * DAY, 4.), (now, 1.)];
    let rising = [(now - 3 * DAY, 1.), (now, 4.)];
    assert_eq!(disk_forecast(now, Some(0.), []), DiskForecast::Reached);
    assert_eq!(disk_forecast(now, Some(-1.), []), DiskForecast::Reached);
    assert_eq!(disk_forecast(now, None, rising), DiskForecast::Unmeasured);
    assert_eq!(
        disk_forecast(now, Some(10.), [(now - 3 * DAY + 1, 1.), (now, 4.)]),
        DiskForecast::ShortHistory
    );
    assert_eq!(
        disk_forecast(now, Some(10.), falling),
        DiskForecast::NotFilling
    );
    assert_eq!(
        disk_forecast(now, Some(366.), rising),
        DiskForecast::BeyondYear
    );
    assert_eq!(
        disk_forecast(now, Some(365.), rising),
        DiskForecast::Date(now + 365 * DAY)
    );
}
