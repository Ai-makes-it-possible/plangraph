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
