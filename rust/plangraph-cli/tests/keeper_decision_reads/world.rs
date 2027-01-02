//! A Keeper daemon over a real decisions origin, seen through a stand-in git.
use super::daemon::{Keeper, Setup};
use super::fixture::git;
use pg_worker_core::{env_check::find_cli, executable_test_support::write_private_executable};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Logs, holds, fails and moves the origin around the calls on the mirror; logs its blob reads.
const STAND_IN: &str = r#"#!/bin/sh
held() {
  n=0
  while [ -e "@CTL@/holding" ] && [ $n -lt 1500 ]; do sleep 0.02; n=$((n+1)); done
}
case " $* " in
*"@MIRROR@ "*)
  case " $* " in
  *" cat-file "*) echo cat-file >>"@CTL@/calls" ;;
  *" show "*) echo show >>"@CTL@/calls" ;;
  *" fetch "*)
    echo fetch >>"@CTL@/calls"
    mv "@CTL@/hold" "@CTL@/holding" 2>/dev/null && held
    rm "@CTL@/blip" 2>/dev/null && exit 128
    [ -e "@CTL@/offline" ] && exit 128 ;;
  *" ls-remote "*)
    echo ls-remote >>"@CTL@/calls"
    mv "@CTL@/hold_next" "@CTL@/hold" 2>/dev/null
    [ -e "@CTL@/hang" ] && exec sleep 30
    [ -e "@CTL@/deaf" ] || [ -e "@CTL@/offline" ] && exit 128
    next=$(ls "@CTL@/moves" | head -n 1)
    if [ -n "$next" ]; then
      mv "@CTL@/moves/$next" "@AUTHOR@/DECISIONS.md" &&
        "@GIT@" -C "@AUTHOR@" -c user.name=fixture -c user.email=fixture@example.invalid \
          commit -qam move >/dev/null &&
        "@GIT@" -C "@AUTHOR@" push -q origin main >/dev/null 2>&1 || exit 1
    fi
    if [ -e "@CTL@/hold_answer" ]; then
      "@GIT@" "$@" >"@CTL@/answer" || exit 1
      mv "@CTL@/hold_answer" "@CTL@/holding" && held
      cat "@CTL@/answer"
      exit 0
    fi
    # Answer and close the pipes in time, then keep the daemon stopped past its deadline.
    if [ -e "@CTL@/late" ]; then
      "@GIT@" "$@" || exit 1
      exec >&- 2>&-
      sleep 1
      (sleep 6; kill -CONT $PPID) </dev/null >/dev/null 2>&1 &
      kill -STOP $PPID
      exit 0
    fi ;;
  esac ;;
esac
exec "@GIT@" "$@"
"#;

pub struct World {
    pub keeper: Keeper,
    root: tempfile::TempDir,
}

/// The decisions document: one row per `(id, decision cell)`.
pub fn document(rows: &[(&str, String)]) -> String {
    let mut text = "| id | project | decision | by |\n|---|---|---|---|\n".to_owned();
    for (id, cell) in rows {
        text.push_str(&format!("| {id} | demo | {cell} | router |\n"));
    }
    text
}

/// The row every fixture starts with: D-0001 closes the named lanes.
pub fn closing(ids: &[&str]) -> (&'static str, String) {
    let keys: Vec<String> = ids.iter().map(|id| format!("demo:{id}")).collect();
    ("D-0001", format!("Close them. Closes: {}", keys.join(" ")))
}

/// The lanes D-0001 closes in every fixture.
pub const LANES: [&str; 12] = [
    "K0", "K1", "K2", "K3", "K4", "K5", "K6", "K7", "K8", "K9", "A", "B",
];

impl World {
    /// Start a daemon, native or without the hooks, or skip without a test database.
    pub fn start(plain: bool) -> Option<Self> {
        Self::start_at(plain, "refs/heads/main")
    }

    pub fn start_at(plain: bool, reference: &str) -> Option<Self> {
        let root = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(root.path()).unwrap();
        for dir in ["demo", "author", "ctl/moves", "bin", "batches"] {
            fs::create_dir_all(base.join(dir)).unwrap();
        }
        git(&base, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        let author = base.join("author");
        git(&author, &["init", "-qb", "main"]);
        fs::write(author.join("DECISIONS.md"), document(&[closing(&LANES)])).unwrap();
        git(&author, &["add", "DECISIONS.md"]);
        git(&author, &["commit", "-qm", "decisions"]);
        git(&author, &["remote", "add", "origin", "../origin.git"]);
        git(&author, &["push", "-q", "origin", "main"]);
        git(&base, &["clone", "-q", "origin.git", "mirror"]);
        let demo = base.join("demo");
        git(&demo, &["init", "-qb", "main"]);
        git(&demo, &["commit", "-q", "--allow-empty", "-m", "seed"]);
        stand_in(&base);
        fs::write(base.join("batches/close.txt"), "closed by the router\n").unwrap();
        let extra = json!({
            "decisions_file": base.join("mirror/DECISIONS.md"),
            "batch_roots": [base.join("batches")],
            "go_row_read_timeout_s": 40,
            // The snapshot rebuild reads the document on its own thread: keep it out of the counts.
            "snapshot_debounce_s": 3600,
        });
        let setup = Setup {
            extra: extra.as_object().unwrap().clone(),
            path: Some(base.join("bin")),
            plain,
        };
        let keeper = Keeper::start_with(&demo, reference, &setup)?;
        Some(Self { keeper, root })
    }

    pub fn base(&self) -> PathBuf {
        fs::canonicalize(self.root.path()).unwrap()
    }

    fn ctl(&self, name: &str) -> PathBuf {
        self.base().join("ctl").join(name)
    }

    /// Switch one behaviour of the stand-in on.
    pub fn set(&self, flag: &str) {
        fs::write(self.ctl(flag), "").unwrap();
    }

    pub fn clear(&self, flag: &str) {
        fs::remove_file(self.ctl(flag)).unwrap();
    }

    /// Queue documents which land, one each, just before the head is asked for.
    pub fn land_before_commit(&self, documents: &[String]) {
        for (index, text) in documents.iter().enumerate() {
            fs::write(self.ctl(&format!("moves/{index}")), text).unwrap();
        }
    }

    /// Wait until a network call is held, then release it with [`World::release`].
    pub fn wait_until_held(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.ctl("holding").exists() {
            assert!(
                Instant::now() < deadline,
                "no call on the decisions remote was held"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn release(&self) {
        self.clear("holding");
    }

    /// The network calls on the decisions mirror since the last [`World::forget_calls`].
    pub fn calls(&self) -> Vec<String> {
        self.logged(&["fetch", "ls-remote"])
    }

    /// The reads of a blob from the decisions mirror since the last [`World::forget_calls`].
    pub fn blob_reads(&self) -> Vec<String> {
        self.logged(&["cat-file", "show"])
    }

    fn logged(&self, commands: &[&str]) -> Vec<String> {
        fs::read_to_string(self.ctl("calls"))
            .unwrap_or_default()
            .lines()
            .filter(|line| commands.contains(line))
            .map(str::to_owned)
            .collect()
    }

    pub fn forget_calls(&self) {
        let _ = fs::remove_file(self.ctl("calls"));
    }

    /// Send one write and return status and body.
    pub fn post(&self, verb: &str, body: Value) -> (u16, Value) {
        self.keeper.poster()(verb, body)
    }

    /// Send one write as the router with the request target and the body exactly as given.
    pub fn post_raw(&self, absolute: bool, verb: &str, body: &str) -> (u16, Value) {
        let (address, authorization) = self.keeper.endpoint();
        let origin = if absolute {
            format!("http://{address}")
        } else {
            String::new()
        };
        let mut stream = TcpStream::connect(&address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        write!(
            stream,
            "POST {origin}/v1/{verb} HTTP/1.1\r\nHost: {address}\r\n\
             Authorization: {authorization}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(body).unwrap())
    }

    /// Create lanes that close on a decision and put them in `claimed`, plus one bystander.
    pub fn seed(&self, ids: &[&str]) {
        let mut items: Vec<Value> = ids.iter().map(|id| decision_lane(id)).collect();
        items.push(super::daemon::lane("OTHER"));
        let keys: Vec<String> = ids
            .iter()
            .chain(["OTHER"].iter())
            .map(|id| format!("demo:{id}"))
            .collect();
        let mut goal = super::daemon::lane("GOAL");
        goal["kind"] = json!("goal");
        goal["depends_on"] = json!(keys);
        items.push(goal);
        self.keeper
            .json("create_items", Some(json!({ "items": items })));
        let ops: Vec<Value> = ids
            .iter()
            .map(|id| json!({"op":"legacy_state","key":format!("demo:{id}"),"state":"claimed"}))
            .collect();
        self.keeper.json("apply_ops", Some(json!({ "ops": ops })));
        self.forget_calls();
    }

    pub fn batch_ref(&self) -> String {
        let path = self.base().join("batches/close.txt");
        let digest = Sha256::digest(fs::read(&path).unwrap());
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        format!("{}@{hex}", path.display())
    }

    /// Two operations per lane: attach the decision, then close on it.
    pub fn close_batch(&self, ids: &[&str]) -> Value {
        let ops: Vec<Value> = ids.iter().flat_map(|id| close_ops(id, "D-0001")).collect();
        json!({"ops": ops, "batch_ref": self.batch_ref()})
    }

    /// Committed rows and events without clocks and hashes, with this world's paths removed.
    pub fn state(&mut self) -> Value {
        let base = self.base().display().to_string();
        let mut out = serde_json::Map::new();
        for (table, columns, order) in [
            ("events", "seq,key,type,actor,role,payload", "seq"),
            (
                "items",
                "key,state,epoch,round,priority,reviewer,claimed_by",
                "key",
            ),
            ("evidence", "key,epoch,kind,ref,verified,detail", "id"),
        ] {
            let query = format!(
                "SELECT row_to_json(t)::text FROM (SELECT {columns} FROM {table} ORDER BY {order}) t"
            );
            let rows: Vec<Value> = self
                .keeper
                .admin
                .query(&query, &[])
                .unwrap()
                .iter()
                .map(|row| {
                    let text: String = row.get(0);
                    scrub(serde_json::from_str(&text.replace(&base, "ROOT")).unwrap())
                })
                .collect();
            out.insert(table.into(), json!(rows));
        }
        out.into()
    }
}

/// Drop values that differ between two runs of the same requests.
fn scrub(mut value: Value) -> Value {
    match &mut value {
        Value::Object(map) => {
            for key in ["ts", "at", "lease_until", "updated_at"] {
                map.remove(key);
            }
            for entry in map.values_mut() {
                *entry = scrub(entry.take());
            }
        }
        Value::Array(rows) => {
            for row in rows {
                *row = scrub(row.take());
            }
        }
        Value::String(text) if text.starts_with('{') => {
            if let Ok(inner) = serde_json::from_str::<Value>(text) {
                return scrub(inner);
            }
        }
        _ => {}
    }
    value
}

pub fn close_ops(id: &str, decision: &str) -> [Value; 2] {
    let key = format!("demo:{id}");
    [
        json!({"op":"add_evidence","key":key,"kind":"decision","ref":{"id":decision}}),
        json!({"op":"close_on_decision","key":key}),
    ]
}

fn decision_lane(id: &str) -> Value {
    let mut lane = super::daemon::lane(id);
    lane["review_tier"] = json!("none");
    lane["evidence_kinds"] = json!(["decision"]);
    let described = lane["description"].as_str().unwrap().to_owned();
    lane["description"] = json!(format!("{described}\nno deploy needed: a fixture lane"));
    lane
}

/// Put the stand-in ahead of git on the daemon's PATH.
fn stand_in(base: &Path) {
    let real = find_cli("git", std::env::var_os("PATH").as_deref()).expect("git on PATH");
    let script = STAND_IN
        .replace("@CTL@", base.join("ctl").to_str().unwrap())
        .replace("@MIRROR@", base.join("mirror").to_str().unwrap())
        .replace("@AUTHOR@", base.join("author").to_str().unwrap())
        .replace("@GIT@", real.to_str().unwrap());
    write_private_executable(base.join("bin/git"), script);
}
