//! `pg-spawnd session-lifecycle ready-verify --marker FILE --json`: the check a watchdog
//! runs before it launches from a ready marker. It answers with the pair to start from, or
//! fails before anything is started.

use crate::session::paths::resolve;
use pg_worker_core::ready_pair::{verify, write_late_notes, Marker};
use serde_json::{json, Value};
use std::path::Path;

const USAGE: &str = "usage: session-lifecycle ready-verify --marker FILE --json";

fn answer(file: &Path) -> Result<Value, String> {
    let marker = Marker::read(file)
        .map_err(|error| format!("ready marker {} unreadable: {error}", file.display()))?;
    let pair = verify(&marker.doc)?;
    let notes = write_late_notes(&marker, &pair)
        .map_err(|error| format!("late notes not written: {error}"))?;
    let mut answer = json!({"handoff": resolve(&pair.handoff),
        "card": pair.card.as_deref().map(resolve), "ready_marker_sha256": marker.sha256});
    if let Some(notes) = notes {
        answer["late_notes"] = json!(resolve(&notes));
    }
    Ok(answer)
}

pub(super) fn command(args: &[String]) -> i32 {
    let [marker, file, format] = args else {
        eprintln!("{USAGE}");
        return 2;
    };
    if marker != "--marker" || format != "--json" {
        eprintln!("{USAGE}");
        return 2;
    }
    match answer(Path::new(file)) {
        Ok(answer) => {
            println!("{answer}");
            0
        }
        Err(why) => {
            eprintln!("session-lifecycle: {why}");
            1
        }
    }
}
