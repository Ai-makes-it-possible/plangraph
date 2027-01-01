use super::tests::{Computer, Sleeper, NOW};
use crate::agent_view_waits::keep_parents;
use serde_json::{json, Value};

const TREE: &str = "home/trees/build";

fn session(computer: &Computer, pid: u32, more: Value) {
    let mut found = json!({"pid":pid,"procStart":"10000","sessionId":format!("s{pid}"),
        "name":format!("lane-{pid}"),"nameSource":"peer"});
    for (key, value) in more.as_object().unwrap() {
        found[key] = value.clone();
    }
    computer.put(&format!("home/.claude/sessions/{pid}.json"), found);
}

fn row<'a>(rows: &'a [Value], name: &str) -> &'a Value {
    let found = rows.iter().find(|row| row["name"] == name);
    found.unwrap_or_else(|| panic!("no {name} in {rows:?}"))
}

#[test]
fn an_agent_started_below_another_names_it_as_its_parent() {
    let computer = Computer::new();
    computer.process(81, 1, 100, &["claude"], TREE);
    session(&computer, 81, json!({"status":"busy"}));
    computer.process(82, 81, 100, &["zsh", "-c", "script"], TREE);
    computer.process(83, 82, 100, &["claude", "-p"], TREE);
    computer.process(84, 1, 100, &["codex", "exec"], TREE);
    let rows = computer.rows();
    assert_eq!(row(&rows, "claude-83")["parent"], "lane-81");
    assert_eq!(row(&rows, "lane-81")["parent"], Value::Null);
    assert_eq!(row(&rows, "lane-81")["wait"], "agents");
    assert_eq!(row(&rows, "codex-84")["parent"], Value::Null);
}

#[test]
fn a_detached_agent_names_the_session_that_started_it_and_nothing_else_of_its_environment() {
    let computer = Computer::new();
    computer.process(85, 1, 100, &["claude"], TREE);
    session(&computer, 85, json!({"status":"busy"}));
    computer.process(86, 1, 100, &["opencode", "run"], TREE);
    computer.put(
        "proc/86/environ",
        "API_KEY=sk-environment-secret\0CLAUDE_CODE_SESSION_ID=s85\0HOME=/srv/x\0",
    );
    let rows = computer.rows();
    assert_eq!(row(&rows, "opencode-86")["parent"], "lane-85");
    let text = computer.view().to_string();
    for word in ["sk-environment", "s85\"", "/srv/x"] {
        assert!(!text.contains(word), "{word} in {text}");
    }
}

#[test]
fn a_record_names_its_parent_also_when_that_has_ended() {
    let computer = Computer::new();
    let sleeper = Sleeper::new();
    computer.put(
        "state/runs/rev-1/record.json",
        json!({"run_id":"rev-1","status":"running","role":"review","pid":sleeper.0.id(),
            "pid_start":sleeper.1,"parent_session":"orchestrator-9"}),
    );
    assert_eq!(computer.rows()[0]["parent"], "orchestrator-9");
}

#[test]
fn a_child_process_says_what_an_agent_waits_for() {
    let computer = Computer::new();
    let waits: [(&[&str], &str); 9] = [
        (&["/usr/bin/cargo", "test", "-p", "x"], "tests"),
        // A build queue puts a shell script in front of the program.
        (&["bash", "/x/bin/cargo", "build"], "build"),
        (
            &["node", "/x/node_modules/.bin/playwright", "test"],
            "tests",
        ),
        (&["cargo", "clippy"], "build"),
        (&["npm", "run", "build"], "build"),
        (&["gh", "run", "watch", "1"], "ci"),
        (&["gh", "pr", "checks", "7", "--watch"], "ci"),
        (&["gh", "pr", "merge", "7"], "merge_queue"),
        (&["pg-spawnd", "wait", "rev-1"], "review"),
    ];
    let reviewer = Sleeper::new();
    computer.put(
        "state/runs/rev-1/record.json",
        json!({"run_id":"rev-1","status":"running","role":"review","pid":reviewer.0.id(),
            "pid_start":reviewer.1}),
    );
    for (pid, (argv, _)) in (100..).step_by(3).zip(waits) {
        computer.process(pid, 1, 100, &["claude", "-p"], TREE);
        computer.process(pid + 1, pid, 100, &["zsh", "-c", "script"], TREE);
        computer.process(pid + 2, pid + 1, 100, argv, TREE);
    }
    computer.process(200, 1, 100, &["claude", "-p"], TREE);
    computer.process(201, 200, 100, &["node", "/x/server-mcp.js"], TREE);
    let rows = computer.rows();
    for (pid, (argv, wait)) in (100..).step_by(3).zip(waits) {
        assert_eq!(
            row(&rows, &format!("claude-{pid}"))["wait"],
            wait,
            "{argv:?}"
        );
    }
    assert_eq!(row(&rows, "claude-200")["wait"], Value::Null);
}

#[test]
fn an_answer_and_a_free_place_are_waits() {
    let computer = Computer::new();
    computer.process(91, 1, 100, &["claude"], TREE);
    session(
        &computer,
        91,
        json!({"status":"waiting","waitingFor":"a secret text"}),
    );
    computer.process(92, 1, 100, &["claude"], TREE);
    session(
        &computer,
        92,
        json!({"status":"idle","kind":"interactive","entrypoint":"cli"}),
    );
    computer.process(93, 1, 100, &["claude"], TREE);
    session(
        &computer,
        93,
        json!({"status":"busy","kind":"interactive","entrypoint":"cli"}),
    );
    let sleeper = Sleeper::new();
    computer.put(
        "state/runs/run-q/record.json",
        json!({"run_id":"run-q","status":"queued","pid":sleeper.0.id(),
            "pid_start":sleeper.1}),
    );
    let rows = computer.rows();
    assert_eq!(row(&rows, "lane-91")["wait"], "owner");
    assert_eq!(row(&rows, "lane-92")["wait"], "owner");
    assert_eq!(row(&rows, "lane-93")["wait"], Value::Null);
    assert_eq!(row(&rows, "run-q")["wait"], "place");
    assert!(!computer.view().to_string().contains("secret text"));
}

#[test]
fn a_parent_once_seen_is_kept_while_its_agent_runs() {
    let previous = json!({"generated_at":NOW,"hosts":[{"host":"a","agents":[
        {"name":"child","parent":"lane-1"},{"name":"other","parent":"lane-2"}]}]});
    let mut data = json!({"hosts":[
        {"host":"a","agents":[{"name":"child","parent":null},{"name":"new","parent":null}]},
        {"host":"b","agents":[{"name":"other","parent":null}]}]});
    keep_parents(&mut data, &previous);
    assert_eq!(data["hosts"][0]["agents"][0]["parent"], "lane-1");
    assert_eq!(data["hosts"][0]["agents"][1]["parent"], Value::Null);
    assert_eq!(data["hosts"][1]["agents"][0]["parent"], Value::Null);
}

/// Two distinct workers with one session cannot identify a detached child's parent.
#[test]
fn a_detached_parent_requires_one_row_for_the_session() {
    let computer = Computer::new();
    for pid in [51, 52] {
        computer.put(
            &format!("home/.claude/jobs/job-{pid}/state.json"),
            json!({"name":format!("job-{pid}"),"state":"working","sessionId":"shared",
                "pid":pid,"procStart":"10000"}),
        );
        computer.process(pid, 1, 100, &["claude"], TREE);
        if pid == 51 {
            session(&computer, pid, json!({"sessionId":"shared"}));
        }
    }
    computer.process(53, 1, 100, &["codex"], TREE);
    computer.put("proc/53/environ", "CLAUDE_CODE_SESSION_ID=shared\0");
    computer.process(54, 51, 100, &["codex"], TREE);
    computer.put("proc/54/environ", "CLAUDE_CODE_SESSION_ID=shared\0");
    let rows = computer.rows();
    assert_eq!(row(&rows, "codex-53")["parent"], Value::Null);
    assert_eq!(row(&rows, "codex-53")["parent_id"], Value::Null);
    assert_eq!(row(&rows, "codex-54")["parent"], "job-51");
}

/// Without an exact job match, a second process of a run can explain its wait and parent.
#[test]
fn an_unreserved_run_can_take_relationships_from_a_secondary_process() {
    let computer = Computer::new();
    computer.put(
        "state/runs/run-a/record.json",
        json!({"run_id":"run-a","session_id":"shared"}),
    );
    computer.put(
        "home/.claude/jobs/retired/state.json",
        json!({"state":"done","run_id":"retired","role":"review"}),
    );
    computer.process(51, 1, 100, &["claude"], "home/trees/worker");
    computer.process(52, 54, 100, &["claude"], "home/trees/secondary");
    computer.process(53, 52, 100, &["pg-spawnd", "wait", "retired"], TREE);
    computer.process(54, 1, 100, &["codex"], TREE);
    for pid in [51, 52] {
        session(&computer, pid, json!({"sessionId":"shared"}));
    }
    let rows = computer.rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let run = row(&rows, "run-a");
    assert_eq!(run["folder"], "worker");
    assert_eq!(run["wait"], "run");
    assert_eq!(run["parent"], "codex-54");
}
