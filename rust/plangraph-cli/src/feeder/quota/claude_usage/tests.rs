use super::*;
use chrono::TimeZone;

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 31, 17, 0, 0).unwrap()
}

fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, 0)
        .unwrap()
        .timestamp()
}

const REPORT: &str =
    "You are currently using your subscription to power your Claude Code usage\n\n\
Current week (all models): 8% used \u{b7} resets Jan 7, 2027, 11am (UTC)\n\
Current week (Fable): 0% used \u{b7} resets Jan 7, 2027, 11am (UTC)\n\n\
What's contributing to your usage?\nLast 24h \u{b7} 6249 requests \u{b7} 48 sessions\n";

#[test]
fn the_all_models_week_is_read_and_model_weeks_are_not() {
    assert_eq!(
        parse(REPORT, now()),
        [Window {
            key: "weekly",
            used_percent: 8.0,
            resets_at: at(2027, 1, 7, 11, 0)
        }]
    );
}

#[test]
fn the_session_line_gives_the_five_hour_window() {
    let text = format!("Current session: 41.5% used \u{b7} resets 9:30pm (UTC)\n{REPORT}");
    let windows = parse(&text, now());
    assert_eq!(windows.len(), 2);
    assert_eq!(
        windows[0],
        Window {
            key: "5h",
            used_percent: 41.5,
            resets_at: at(2026, 12, 31, 21, 30)
        }
    );
    // A time of day that has passed means the next day.
    let next = parse("Current session: 1% used \u{b7} resets 3pm (UTC)\n", now());
    assert_eq!(next[0].resets_at, at(2027, 1, 1, 15, 0));
    // A day without a year is the next such day.
    let day = parse(
        "Current week (all models): 1% used \u{b7} resets Jan 3, 12am (UTC)\n",
        now(),
    );
    assert_eq!(day[0].resets_at, at(2027, 1, 3, 0, 0));
}

#[test]
fn a_missing_repeated_or_malformed_line_is_unknown_never_zero() {
    let week = "Current week (all models): 8% used \u{b7} resets Jan 7, 2027, 11am (UTC)";
    for text in [
        "",
        "Current week (Fable): 0% used \u{b7} resets Jan 7, 2027, 11am (UTC)\n",
        "Current week (all models): used \u{b7} resets Jan 7, 2027, 11am (UTC)\n",
        "Current week (all models): 101% used \u{b7} resets Jan 7, 2027, 11am (UTC)\n",
        "Current week (all models): -1% used \u{b7} resets Jan 7, 2027, 11am (UTC)\n",
        "Current week (all models): 8% used resets Jan 7, 2027, 11am (UTC)\n",
        "Current week (all models): 8% used \u{b7} resets Jan 7, 2027, 11am\n",
        "Current week (all models): 8% used \u{b7} resets Jan 7, 2027, 11am (Nowhere/Zone)\n",
        "Current week (all models): 8% used \u{b7} resets Jan 7, 2027, 13am (UTC)\n",
        "Current week (all models): 8% used \u{b7} resets Foo 7, 2027, 11am (UTC)\n",
        "Current week (all models): 8% used \u{b7} resets Dec 30, 2026, 11am (UTC)\n",
    ] {
        assert!(parse(text, now()).is_empty(), "{text}");
    }
    // The same label twice is ambiguous.
    assert!(parse(&format!("{week}\n{week}\n"), now()).is_empty());
}

#[test]
fn the_row_carries_the_remaining_percent_and_nothing_of_the_text() {
    let windows = parse(REPORT, now());
    let rows = rows(&windows, Some("seat-a"), now());
    assert_eq!(
        rows,
        [
            json!({"provider":"claude","connection_id":"seat-a","window_key":"weekly",
            "remaining_percentage":92.0,"next_reset_at":at(2027, 1, 7, 11, 0),
            "created_at":"2026-12-31T17:00:00Z"})
        ]
    );
    assert!(!rows[0].to_string().contains("sessions"));
}

#[test]
fn a_recent_artifact_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("claude.json");
    assert!(!recent(&file, SystemTime::now()));
    std::fs::write(&file, "{}").unwrap();
    assert!(recent(&file, SystemTime::now()));
    assert!(!recent(&file, SystemTime::now() + Duration::from_secs(601)));
}
