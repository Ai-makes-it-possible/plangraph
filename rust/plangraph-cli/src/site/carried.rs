//! The `Carried messages` part of `resume-digest`: the messages other sessions sent to the
//! predecessor of a role that no turn of it took. The predecessor is found through the launch
//! records and its transcript is only read. See `docs/SESSION-LIFECYCLE.md`.

use crate::{handoff_check::Places, site::resume::role_of};
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs,
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    sync::LazyLock,
};

/// How many older sessions are read before one of them must have answered.
const LOOK_BACK: usize = 5;
/// The most bytes of message lines the page takes.
const SHOWN_MAX: usize = 1 << 16;

static MESSAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<cross-session-message\b([^>]*)>(.*)</cross-session-message>")
        .expect("static pattern")
});
static SENDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bfrom(-name)?="([^"]*)""#).expect("static pattern"));

/// One queued input of the predecessor.
struct Queued {
    time: String,
    raw: String,
    /// It reached a turn's input; the turn has not answered yet.
    delivered: bool,
    taken: bool,
}

/// The queued inputs of one transcript, followed row by row.
#[derive(Default)]
struct Replay {
    inputs: Vec<Queued>,
    queue: VecDeque<usize>,
    answers: HashSet<String>,
    /// The first input no turn has taken yet.
    open: usize,
}

impl Replay {
    fn row(&mut self, row: &Value) {
        if row["isSidechain"] == true {
            return;
        }
        match row["type"].as_str() {
            Some("queue-operation") => self.operation(row),
            Some("user") => self.delivery(&row["message"]["content"]),
            Some("attachment") => self.delivery(&row["attachment"]["prompt"]),
            Some("assistant") => self.answer(row),
            _ => {}
        }
    }

    fn operation(&mut self, row: &Value) {
        match row["operation"].as_str() {
            Some("enqueue") => {
                self.queue.push_back(self.inputs.len());
                self.inputs.push(Queued {
                    time: row["timestamp"].as_str().unwrap_or("-").to_owned(),
                    raw: row["content"].as_str().unwrap_or_default().to_owned(),
                    delivered: false,
                    taken: false,
                });
            }
            Some("dequeue") => {
                if let Some(index) = self.queue.pop_front() {
                    self.inputs[index].delivered = true;
                }
            }
            // A turn under way consumed one input; its attachment row says which.
            Some("remove") => {
                if self
                    .queue
                    .front()
                    .is_some_and(|index| self.inputs[*index].delivered)
                {
                    self.queue.pop_front();
                }
            }
            Some("popAll") => self.queue.clear(),
            _ => {}
        }
    }

    /// Mark the oldest waiting input whose text this turn input carries.
    fn delivery(&mut self, content: &Value) {
        let text = match content {
            Value::String(text) => text.clone(),
            Value::Array(blocks) => blocks
                .iter()
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => return,
        };
        let carried = |input: &Queued| {
            let raw = input.raw.trim();
            !raw.is_empty() && text.contains(raw)
        };
        if let Some(input) = self.inputs[self.open..]
            .iter_mut()
            .find(|input| !input.taken && !input.delivered && carried(input))
        {
            input.delivered = true;
        }
    }

    /// A new answer takes every delivered input. More blocks of an answer that had begun,
    /// and an error the client wrote itself, take none.
    fn answer(&mut self, row: &Value) {
        if row["isApiErrorMessage"] == true || row["message"]["model"] == "<synthetic>" {
            return;
        }
        if let Some(id) = row["message"]["id"].as_str() {
            if !self.answers.insert(id.to_owned()) {
                return;
            }
        }
        for input in &mut self.inputs[self.open..] {
            input.taken |= input.delivered;
        }
        while self.inputs.get(self.open).is_some_and(|input| input.taken) {
            self.open += 1;
        }
    }
}

/// The inputs of a transcript that no turn took, and whether the session answered at all.
/// Rows that are not JSON are passed over.
fn untaken(transcript: &Path) -> io::Result<(Vec<(String, String)>, bool)> {
    if !fs::metadata(transcript)?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let mut replay = Replay::default();
    for line in BufReader::new(fs::File::open(transcript)?).split(b'\n') {
        if let Ok(row) = serde_json::from_slice::<Value>(&line?) {
            replay.row(&row);
        }
    }
    let answered = !replay.answers.is_empty();
    let left = replay
        .inputs
        .into_iter()
        .filter(|input| !input.taken)
        .map(|input| (input.time, input.raw))
        .collect();
    Ok((left, answered))
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// The launch records of the role's numbered sessions, by counter.
fn sessions(routing: &Path, role: &str) -> BTreeMap<u64, Value> {
    let launch = routing.join("launch");
    let numbered = fs::read_dir(launch.join("sessions"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"));
    let mut found = BTreeMap::new();
    for path in [
        launch.join(format!("{role}.json")),
        launch.join(format!("{role}.pending.json")),
    ]
    .into_iter()
    .chain(numbered)
    {
        let Some(record) = read_json(&path) else {
            continue;
        };
        let counter = record["session_name"]
            .as_str()
            .filter(|name| role_of(name, &BTreeMap::new()) == role)
            .and_then(|name| name.rsplit_once('-')?.1.parse().ok());
        if let Some(counter) = counter {
            found.insert(counter, record);
        }
    }
    found
}

/// The sessions of the role older than the one asking (known by its session or job id), else
/// all of them; newest first.
fn older(places: &Places, role: &str, job: Option<&Path>) -> Vec<Value> {
    let mut sessions = sessions(&places.routing, role);
    let job = job
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    let own = sessions
        .iter()
        .find(|(_, record)| {
            let is =
                |key: &str, id: &Option<String>| id.as_deref().is_some_and(|id| record[key] == id);
            is("session_id", &places.session_id) || is("job_id", &job)
        })
        .map(|(counter, _)| *counter);
    if let Some(own) = own {
        sessions.retain(|counter, _| *counter < own);
    }
    sessions.into_values().rev().collect()
}

/// The transcript of a recorded session: the one its job state names, else the file of its
/// session id.
fn transcript(places: &Places, record: &Value) -> Option<PathBuf> {
    let plain = |key: &str| {
        record[key]
            .as_str()
            .filter(|id| !id.is_empty() && !id.contains(['/', '\\', '.']))
    };
    let linked = plain("job_id")
        .and_then(|job| read_json(&places.claude.join("jobs").join(job).join("state.json")))
        .and_then(|state| state["linkScanPath"].as_str().map(PathBuf::from))
        .filter(|path| path.extension().is_some_and(|e| e == "jsonl") && path.is_file());
    linked.or_else(|| {
        let file = format!("{}.jsonl", plain("session_id")?);
        fs::read_dir(places.claude.join("projects"))
            .ok()?
            .flatten()
            .map(|project| project.path().join(&file))
            .find(|path| path.is_file())
    })
}

/// Text for the page: secret-shaped parts and control characters removed, lines kept.
fn shown(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    pg_worker_core::redact::redact(&flat)
}

/// One message as its head line, its text and the transcript that holds it.
fn message(time: &str, raw: &str, transcript: &Path) -> Option<(String, String, PathBuf)> {
    let found = MESSAGE.captures(raw)?;
    let names: Vec<_> = SENDER.captures_iter(&found[1]).collect();
    let sender = names
        .iter()
        .find(|name| name.get(1).is_some())
        .or_else(|| names.first())
        .map_or("unknown sender", |name| {
            name.get(2).map_or("", |m| m.as_str())
        });
    let id: String = Sha256::digest(format!("{time}\n{raw}"))
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let head = format!("- {time} from {} [message {id}]", shown(sender));
    let text = shown(found[2].trim_matches('\n'));
    Some((head, text, transcript.to_owned()))
}

/// The page lines for `role`; `job` is the job directory of the session asking. A session that
/// never answered (a start that was given up) does not hide the one before it.
pub fn section(places: &Places, role: &str, job: Option<&Path>) -> Vec<String> {
    let records = older(places, role, job);
    let mut from = None;
    let mut notes = Vec::new();
    let mut messages = Vec::new();
    for record in records.iter().take(LOOK_BACK) {
        let name = record["session_name"].as_str().unwrap_or(role).to_owned();
        let Some(path) = transcript(places, record) else {
            let host = record["host"].as_str().unwrap_or("this computer");
            notes.push(format!(
                "note: no transcript of {name} on this computer (it ran on {host}); its messages are not known"
            ));
            continue;
        };
        match untaken(&path) {
            Ok((inputs, answered)) => {
                // The messages of older sessions come first on the page.
                let mut found: Vec<_> = inputs
                    .iter()
                    .filter_map(|(time, raw)| message(time, raw, &path))
                    .collect();
                found.append(&mut messages);
                messages = found;
                from = Some(name);
                if answered {
                    break;
                }
            }
            Err(error) => notes.push(format!(
                "note: cannot read {}: {error}; its messages are not known",
                path.display()
            )),
        }
    }
    let Some(from) = from else {
        if notes.is_empty() {
            notes.push("note: no predecessor found".into());
        }
        notes.insert(0, "== Carried messages".into());
        return notes;
    };
    let count = match messages.len() {
        0 => "none".to_owned(),
        count => count.to_string(),
    };
    let mut lines = vec![format!("== Carried messages from {from}: {count}")];
    lines.append(&mut notes);
    let mut used = 0;
    for (index, (head, text, path)) in messages.iter().enumerate() {
        used += head.len() + text.len();
        if used > SHOWN_MAX {
            lines.push(format!(
                "{} more, see {}",
                messages.len() - index,
                path.display()
            ));
            break;
        }
        lines.push(head.clone());
        lines.extend(text.lines().map(|line| format!("  {line}")));
    }
    lines
}
