use super::*;

/// Exercise both job creation orders and intentionally permute the scanned workers.
fn collect(computer: &Computer, reverse: bool) -> Value {
    let home = computer.path("home");
    let mut workers = scan(&computer.path("proc"), &home).unwrap();
    if reverse {
        workers.reverse();
    }
    local(&home, &computer.path("state"), HERE, NOW, Some(Ok(workers)))["agents"].take()
}

/// The named worker owns state and relationships regardless of input order.
#[test]
fn job_and_process_order_do_not_change_rows() {
    let worker = Sleeper::new();
    let (pid, start) = (worker.0.id(), worker.1);
    let mut expected = None;
    for reverse in [false, true] {
        let computer = Computer::new();
        let unpaired = Sleeper::new();
        let mut jobs = [
            (
                "first",
                json!({"state":"blocked","pid":51,"procStart":"10000"}),
            ),
            (
                "second",
                json!({"state":"working","pid":pid,"procStart":start.to_string()}),
            ),
            ("third", json!({"state":"blocked"})),
        ];
        if reverse {
            jobs.reverse();
        }
        for (name, mut job) in jobs {
            job["sessionId"] = json!("shared");
            computer.put(&format!("home/.claude/jobs/{name}/state.json"), job);
        }
        computer.put(
            ROSTER,
            json!({"workers":{"third":{"pid":unpaired.0.id(),"procStart":unpaired.1.to_string()}}}),
        );
        computer.put(
            "state/runs/run-a/record.json",
            json!({"run_id":"run-a","session_id":"shared","proc":{"pid":pid,"start_time":start},
                "item":"demo:BUILD-2","model":"model-record","parent_session":"old-owner"}),
        );
        computer.process(41, 1, 100, &["codex"], "home/trees/other-parent");
        computer.process(42, 1, 100, &["codex"], "home/trees/right-parent");
        computer.process(50, 41, 100, &["claude"], "home/trees/other");
        computer.process(51, 41, 100, &["claude"], "home/trees/first");
        computer.started(
            pid,
            42,
            start,
            &["claude", "--model", "model-b"],
            "home/trees/second",
        );
        computer.process(53, 50, 100, &["cargo", "test"], "home/trees/other");
        computer.process(54, pid, 100, &["cargo", "check"], "home/trees/second");
        for (pid, start) in [(50, 10000), (51, 10000), (pid, start)] {
            computer.put(
                &format!("home/.claude/sessions/{pid}.json"),
                json!({"sessionId":"shared","procStart":start.to_string()}),
            );
        }
        let forward = collect(&computer, false);
        assert_eq!(collect(&computer, true), forward);
        if let Some(expected) = &expected {
            assert_eq!(&forward, expected);
        }
        let rows = forward.as_array().unwrap();
        assert_eq!(rows.len(), 4, "{rows:?}");
        let run = rows.iter().find(|row| row["name"] == "run-a").unwrap();
        for (key, value) in [
            ("state", "working"),
            ("wait", "build"),
            ("parent", "codex-42"),
            ("folder", "second"),
            ("model", "model-b"),
            ("item", "demo:BUILD-2"),
        ] {
            assert_eq!(run[key], value, "{key}: {rows:?}");
        }
        let first = rows.iter().find(|row| row["name"] == "first").unwrap();
        assert_eq!(first["folder"], "first");
        assert_eq!(first["state"], "blocked");
        assert_eq!(first["wait"], "owner");
        assert_ne!(run["id"], first["id"]);
        expected = Some(forward);
    }
}

/// A listed job with no scanned worker does not add a row for the same session.
#[test]
fn a_shared_session_with_one_worker_has_one_job_row_in_both_orders() {
    for reverse in [false, true] {
        let computer = Computer::new();
        let worker = Sleeper::new();
        let (pid, start) = (worker.0.id(), worker.1);
        let [matched, unmatched] = if reverse {
            ["first", "second"]
        } else {
            ["second", "first"]
        };
        computer.put(
            &format!("home/.claude/jobs/{unmatched}/state.json"),
            json!({"sessionId":"shared","state":"blocked","name":"unmatched"}),
        );
        computer.put(
            &format!("home/.claude/jobs/{matched}/state.json"),
            json!({"sessionId":"shared","state":"working","name":"matched"}),
        );
        computer.put(
            ROSTER,
            json!({"workers":{matched:{"sessionId":"shared","pid":pid,"procStart":start.to_string()}}}),
        );
        computer.started(pid, 1, start, &["claude"], "home/trees/worker");
        let rows = computer.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["name"], "matched");
        assert_eq!(rows[0]["state"], "working");
        assert_eq!(rows[0]["wait"], Value::Null);
    }
}

/// Two listed records that explicitly name different workers keep their own rows.
#[test]
fn session_records_can_name_distinct_workers_of_one_session() {
    let computer = Computer::new();
    let (one, two) = (Sleeper::new(), Sleeper::new());
    let mut workers = serde_json::Map::new();
    for (worker, name, state) in [(&one, "one", "working"), (&two, "two", "blocked")] {
        let (pid, start) = (worker.0.id(), worker.1);
        workers.insert(
            name.to_owned(),
            json!({"sessionId":"shared","pid":pid,"procStart":start.to_string()}),
        );
        computer.put(
            &format!("state/sessions/{name}.json"),
            json!({"name":name,"session_id":"shared","pid":pid,"pid_start":start}),
        );
        computer.put(
            &format!("home/.claude/jobs/{name}/state.json"),
            json!({"state":state,"sessionId":"shared","name":format!("job-{name}")}),
        );
        computer.started(pid, 1, start, &["claude"], &format!("home/trees/{name}"));
    }
    computer.put(ROSTER, json!({"workers":workers}));
    let rows = computer.rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    for (row, name, state) in [(&rows[0], "one", "working"), (&rows[1], "two", "blocked")] {
        assert_eq!(row["name"], name);
        assert_eq!(row["folder"], name);
        assert_eq!(row["state"], state);
        assert_eq!(row["runtime"], "spawner-run");
    }
    assert_ne!(rows[0]["id"], rows[1]["id"]);
}
