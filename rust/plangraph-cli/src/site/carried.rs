//! The `Carried messages` part of `resume-digest`: the messages other sessions sent to the
//! predecessor of a role that reached it after its card, and those before it that no turn
//! took. A later turn is no proof that a message was handled, so what came after the card is
//! carried either way. The predecessor is found through the launch records and its transcript
//! is only read. See `docs/SESSION-LIFECYCLE.md`.

mod sources;

use super::predecessor::{session_running, Places};
use chrono::{DateTime, Utc};
use pg_worker_core::run::record_file::{self, open_record};
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sources::{predecessors, read_json};
use std::{
    collections::{HashSet, VecDeque},
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{Duration, Instant},
};

/// How many older sessions are read before one of them must have answered.
const LOOK_BACK: usize = 5;
/// The most bytes of message lines the page takes.
const SHOWN_MAX: usize = 1 << 16;
/// The longest wait for a predecessor that is still being stopped.
const STOP_WAIT: Duration = Duration::from_secs(30);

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
    /// It left the queue or reached a turn's input; the turn has not answered yet.
    delivered: bool,
    /// The input row that carries its text was seen.
    carried: bool,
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
                    carried: false,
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
        // One row carries one input: of two equal texts, the second stays waiting.
        if let Some(input) = self.inputs[self.open..]
            .iter_mut()
            .find(|input| !input.taken && !input.carried && carried(input))
        {
            input.delivered = true;
            input.carried = true;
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

/// The inputs of a transcript to carry, and whether the session answered at all: those that
/// no turn took, and every one since `card`, or all of them without a card. Rows that are not
/// JSON are passed over.
fn carried_inputs(
    transcript: &Path,
    card: Option<DateTime<Utc>>,
) -> io::Result<(Vec<Queued>, bool)> {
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
    let since_card = |input: &Queued| {
        card.is_none_or(|card| {
            DateTime::parse_from_rfc3339(&input.time).map_or(true, |at| at >= card)
        })
    };
    replay
        .inputs
        .retain(|input| !input.taken || since_card(input));
    Ok((replay.inputs, answered))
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
        .replace("\r\n", "\n")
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
fn message(input: &Queued, transcript: &Path) -> Option<(String, String, PathBuf)> {
    let (time, raw) = (&input.time, &input.raw);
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
    let note = if input.taken {
        " (a turn followed it; that is no proof it was handled)"
    } else {
        ""
    };
    let head = format!("- {time} from {} [message {id}]{note}", shown(sender));
    let text = shown(found[2].trim_matches('\n'));
    Some((head, text, transcript.to_owned()))
}

/// Wait for a predecessor that is still running to be stopped, so that what reaches it until
/// then is read; a note when it does not stop.
fn wait_for_stop(places: &Places, role: &str, record: &Value) -> Option<String> {
    let name = record["session_name"].as_str()?;
    let deadline = Instant::now() + STOP_WAIT;
    while session_running(places, name, record["session_id"].as_str()) {
        if Instant::now() >= deadline {
            return Some(format!(
                "note: {name} was still running: messages sent to it after this was read are not listed; run `plangraph resume-digest --role {role}` again once it has stopped"
            ));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    None
}

struct ReadyDigest {
    id: String,
    routing: PathBuf,
    stopped: bool,
}

fn ready_digest(role: &str) -> Result<Option<ReadyDigest>, &'static str> {
    let Some(path) = std::env::var_os("PLANGRAPH_READY_DIGEST_FILE").map(PathBuf::from) else {
        return Ok(None);
    };
    let read = || {
        let directory = path.parent()?;
        let launch = directory.parent()?;
        if !path.is_absolute()
            || path.file_name()?.to_str()? != "digest.json"
            || !directory.file_name()?.to_str()?.starts_with("ready-")
            || launch.file_name()?.to_str()? != "launch"
        {
            return None;
        }
        let stored = record_file::read_json(&path).ok()?;
        let supplied =
            serde_json::from_str::<Value>(&std::env::var("PLANGRAPH_READY_DIGEST").ok()?).ok()?;
        let (bound_role, id, card): (String, String, PathBuf) =
            serde_json::from_value(stored.clone()).ok()?;
        if bound_role != role || card.parent() != Some(directory) || stored != supplied {
            return None;
        }
        let mut receipt = String::new();
        let stopped = open_record(&directory.join("digest.stopped"))
            .is_ok_and(|file| file.take(37).read_to_string(&mut receipt).is_ok() && receipt == id);
        Some(ReadyDigest {
            id,
            routing: launch.parent()?.to_owned(),
            stopped,
        })
    };
    read()
        .map(Some)
        .ok_or("ready digest binding unavailable; run the same command again")
}

/// The page lines for `role`; `job` is the job directory of the session asking. A session that
/// never answered (a start that was given up) does not hide the one before it.
pub(super) fn section(places: &Places, role: &str, job: Option<&Path>) -> Vec<String> {
    let ready = match ready_digest(role) {
        Ok(ready) => ready,
        Err(note) => return vec!["== Carried messages".into(), format!("note: {note}")],
    };
    let bound = ready.as_ref().map(|ready| Places {
        routing: ready.routing.clone(),
        home: places.home.clone(),
        claude: places.claude.clone(),
        session_id: places.session_id.clone(),
    });
    let (records, own, card) = predecessors(bound.as_ref().unwrap_or(places), role, job);
    let mut from = None;
    let mut notes = Vec::new();
    if let Some(ready) = ready {
        if !records
            .first()
            .is_some_and(|record| record["session_id"] == ready.id)
        {
            return vec![
                "== Carried messages".into(),
                "note: ready predecessor binding could not be resolved".into(),
            ];
        }
        notes.push(if ready.stopped {
            "Predecessor stop verified.".into()
        } else {
            "Preview: the predecessor's stop has not been verified. Give a startup response if needed, then run the same command again before acting on these orders.".into()
        });
    } else if let Some(newest) = records.first().filter(|_| own) {
        notes.extend(wait_for_stop(places, role, newest));
    } else if std::env::var_os("PLANGRAPH_READY_DIGEST").is_some() {
        notes.push("Preview: run the bound command from the startup prompt again before acting on these orders.".into());
    }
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
        match carried_inputs(&path, card) {
            Ok((inputs, answered)) => {
                // The messages of older sessions come first on the page.
                let mut found: Vec<_> = inputs
                    .iter()
                    .filter_map(|input| message(input, &path))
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
    // The newest messages matter most: the page is filled from the end.
    let mut shown = Vec::new();
    let mut used = 0;
    for (index, (head, text, path)) in messages.iter().enumerate().rev() {
        let mut block = vec![head.clone()];
        block.extend(text.lines().map(|line| format!("  {line}")));
        used += block.iter().map(|line| line.len() + 1).sum::<usize>();
        if used > SHOWN_MAX {
            lines.push(format!(
                "{} earlier not shown, see {}",
                index + 1,
                path.display()
            ));
            break;
        }
        shown.push(block);
    }
    lines.extend(shown.into_iter().rev().flatten());
    lines
}
