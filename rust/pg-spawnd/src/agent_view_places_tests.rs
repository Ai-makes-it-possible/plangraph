//! The limit of places goes out before the run records are counted, so a count that does not
//! end costs only the count.
use super::*;
use std::path::Path;

/// One live native writer of the state folder.
fn writer(home: &Path, id: &str) {
    let folder = home.join("state/runs").join(id);
    std::fs::create_dir_all(&folder).unwrap();
    let record = json!({"run_id":id,"run_kind":"native-codex","role":"implement",
        "status":"running"});
    std::fs::write(folder.join("record.json"), record.to_string()).unwrap();
}

/// A computer whose profile gives it five writer places and which runs one writer.
fn computer() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let registry = json!({"version":1,"self":"box-a","hosts":[{"id":"box-a","aliases":[],
        "repos":{"plangraph":{"root":path.join("checkout")}}}]});
    std::fs::create_dir_all(path.join(".config/plangraph")).unwrap();
    std::fs::write(
        path.join(".config/plangraph/hosts.json"),
        registry.to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(path.join("checkout/configuration/hosts")).unwrap();
    std::fs::write(
        path.join("checkout/configuration/hosts/box-a.toml"),
        "host = \"box-a\"\nwriter_places = 5\n",
    )
    .unwrap();
    writer(path, "run-first");
    home
}

/// What this computer's own files say, whatever the variables of the test process are.
fn configured(home: &Path) -> Configured {
    Configured::read_from(home, &home.join(".config/plangraph"), None)
}

#[test]
fn places_are_counted_after_their_limit_went_out() {
    let home = computer();
    let from = Sources {
        host: configured(home.path()),
        probe: None,
        home: home.path().to_owned(),
        state: home.path().join("state"),
        until: Instant::now() + LIMIT,
    };
    let (_, places) = SECTIONS[3];
    let found = places(&from, &|part| {
        assert_eq!(part, json!({"used":null,"allowed":5}));
        writer(home.path(), "run-late");
    });
    assert_eq!(found, json!({"used":2,"allowed":5}));
}

// It starts a program of a POSIX system as the measuring process.
#[cfg(unix)]
#[test]
fn a_count_that_does_not_end_leaves_the_limit_and_names_the_timeout() {
    // The production section, held where its limit is out and its count has not begun.
    const STALLED: [Section; 1] = [("places", |from, early| {
        let (_, places) = SECTIONS[3];
        places(from, &|part| {
            early(part);
            thread::sleep(Duration::from_secs(60));
        })
    })];
    let home = computer();
    let mut printed = Vec::new();
    let until = Instant::now() + LIMIT;
    measure(
        home.path().to_owned(),
        home.path().join("state"),
        until,
        configured,
        || None,
        MeasurementPlan {
            sections: &STALLED,
            capture_receipts: false,
        },
        &mut printed,
    )
    .unwrap();
    let (sender, lines) = mpsc::channel();
    for line in String::from_utf8(printed).unwrap().lines() {
        sender.send(line.to_owned()).unwrap();
    }
    drop(sender);
    // A measuring process that was started makes what is missing a timeout.
    let mut process = Command::new("true");
    lead_session(&mut process);
    let measurement = Measurement {
        lines,
        process: Some(process.spawn().unwrap()),
        read_until: until,
        until,
    };
    let (numbers, _, late) = measurement.finish();
    assert_eq!(numbers["places"], json!({"used":null,"allowed":5}));
    assert!(
        late.contains(&json!({"source":"places","reason":"timeout"})),
        "{late:?}"
    );
}
