//! Run the landing tick on a controller fed by the worker's lifecycle journal.
use super::*;

impl Site {
    pub(super) fn daemon(&self) -> Process {
        self.daemon_at(&self.state, &self.socket)
    }

    /// Start the ordinary daemon on the writer or controller state directory.
    fn daemon_at(&self, state: &Path, socket: &Path) -> Process {
        let mut command = self.command(crate::spawnd_env::spawnd_binary());
        if state != self.state {
            command.env("PG_SPAWND_ADAPTER", self.tools.join("owner-pages"));
        }
        command
            .args(["serve", "--no-scope", "--socket"])
            .arg(socket)
            .arg("--state")
            .arg(state);
        let (stderr, child) = crate::spawnd_socket::spawn(&mut command, socket);
        let mut daemon = Process(child);
        crate::spawnd_socket::wait_connect(
            socket,
            Duration::from_secs(10),
            Some((&mut daemon.0, &stderr)),
        );
        daemon
    }

    /// Import the worker's handover and vote into an initially empty controller.
    pub(super) fn import_worker_handover(
        &self,
        run: &Path,
        receipt: &Value,
    ) -> (Process, PathBuf, PathBuf) {
        let controller = self.home().join("controller-state");
        let controller_run = controller.join("runs").join(run.file_name().unwrap());
        let socket = self.home().join("controller.sock");
        let mirror = self.home().join("review-mirror");
        let mirrored_seat = mirror.join("fixture/run-review");
        let answer = pg_worker_core::run::record_file::read_bytes(
            &self.state.join("runs/run-review/record.json"),
        )
        .unwrap();
        pg_worker_core::run::record_io::atomic_write_private(
            &mirrored_seat.join("record.json"),
            &answer,
        )
        .unwrap();
        pg_worker_core::run::record_io::atomic_write_private(
            &self.home().join(".local/share/plangraph/keeper.json"),
            json!({"spawner_records_dir":mirror}).to_string().as_bytes(),
        )
        .unwrap();
        // The feeder supplies this receipt through ONE-PIPELINE-H1-FEEDER-PICK-IS-HANDED-OVER.
        let mut pick = receipt.clone();
        pick["state"] = json!("picked");
        pick["wish"] = json!("demo:WISH-FIXTURE");
        pick["card_digest"] = json!("fixture-card");
        pick["brief_digest"] = json!("fixture-brief");
        pick["created"] = pick["time"].clone();
        pick["expires"] = json!("2099-01-01T00:00:00Z");
        pick["start_given_by"] = json!("operator");
        pg_worker_core::run::chain_record::write(
            &self.state,
            &serde_json::from_value::<
                pg_worker_core::run::chain_record::Receipt<pg_worker_core::run::chain_record::Pick>,
            >(pick)
            .unwrap(),
        )
        .unwrap();
        pg_worker_core::run::record_io::ensure_private_dir(&controller).unwrap();
        self.write(
            ".config/plangraph/ps-hosts.json",
            r#"{"hosts":[{"name":"fixture","target":"fixture"}]}"#,
        );
        assert!(!controller_run.exists());
        let daemon = self.daemon_at(&controller, &socket);
        self.until("controller handover and vote", || {
            let record_path = controller_run.join("record.json");
            let copied = pg_worker_core::run::record_file::read_json(&record_path).ok()?;
            (copied["origin_receipt"] == true
                && copied["final_head"] == receipt["reviewed_head"]
                && controller_run.join("chain/landing.json").is_file()
                && controller_run.join("chain/vote.json").is_file())
            .then_some(())
        });
        (daemon, controller, controller_run)
    }

    /// Run the controller's queue against the picked batches imported into its own state.
    pub(super) fn tick(&self, state: &Path, selector: &str) {
        let child = self
            .command(std::env::current_exe().unwrap())
            .env("FIXTURE_TICK", self.home())
            .env("PLANGRAPH_REPO", "demo/repo")
            .env("PG_HOST_ROLES", "worker")
            .env("PG_LAND_QUEUE_MODE", "act")
            .env("PG_LAND_QUEUE_ACT_PR", selector)
            .env("PLANGRAPH_SPAWN_STATE", state)
            .args(["--exact", "landing_restart::queue_process", "--nocapture"])
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        let last = read_json(&self.state.join("land-queue/last.json"));
        assert_eq!(last["unreadable"], json!([]), "{last}");
    }

    /// Pass the merge's citation through the production Keeper review command.
    pub(super) fn close_evidence(&self, head: &str) {
        let mut child = self
            .command(std::env::current_exe().unwrap())
            .env("FIXTURE_CLOSE_EVIDENCE", "1")
            .args([
                "--exact",
                "landing_restart::controller::close_evidence_process",
                "--nocapture",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(
            child.stdin.take().unwrap(),
            &json!({
                "runs_dir":self.state.join("runs"),"runs":["run-review"],"key":ITEM,"head":head,
            }),
        )
        .unwrap();
        let reply = child.wait_with_output().unwrap();
        assert!(reply.status.success(), "{reply:?}");
        let output = String::from_utf8(reply.stdout).unwrap();
        let witness = output
            .lines()
            .find_map(|line| serde_json::from_str::<Value>(line).ok())
            .unwrap();
        assert_eq!(witness[0]["run_id"], "run-review");
    }
}

#[test]
fn close_evidence_process() {
    if std::env::var_os("FIXTURE_CLOSE_EVIDENCE").is_some() {
        assert_eq!(
            plangraph_cli::keeper_policy::run(&["review-vote".into()]),
            0
        );
    }
}

/// Serve one page from the worker's journal in place of remote transport.
pub(super) fn worker_page(home: &Path, args: &[&str]) -> Value {
    assert_eq!(&args[2..4], ["runs", "--changed-since"]);
    let request: Value = serde_json::from_str(args[4]).unwrap();
    let cursor = request["hosts"]["fixture"].as_u64().unwrap_or(0);
    let page =
        pg_worker_core::run::lifecycle::page(&home.join(".local/state/plangraph"), cursor).unwrap();
    json!({"hosts":{"fixture":page}})
}

/// Save the dispatch record, retaining the unanswered attempt for later readers.
pub(super) fn review_record(home: &Path, args: &[&str]) -> Value {
    let card: Value = serde_json::from_str(arg(args, "--card")).unwrap();
    let head = &card["diff_ref"]["head"];
    let now = pg_worker_core::run::finalize::now();
    let state = Path::new(arg(args, "--state"));
    let unanswered = home.join("retry-review").is_file()
        && !state.join("runs/run-unanswered/record.json").is_file();
    let id = if unanswered {
        "run-unanswered"
    } else {
        "run-review"
    };
    let record = json!({"run_id":id,"role":"review","status":"completed","exit_code":0,
        "ended":now,"expected_end":now + 60.0,"native_review_ticket":card["native_review_ticket"],
        "head_sha":head,"host":"fixture","native_writer_run":card["native_writer_run"],"item_keys":card["item_keys"],
        "chosen_leg":{"id":"fixture-seat","tool_mode":"tools"},
        "served_model":"claude-sonnet-5-6","served_family":"anthropic","witness_kind":"native_harness",
        "attempts":[{"status":"completed","served_model":"claude-sonnet-5-6","served_family":"anthropic",
            "witness_kind":"native_harness","finish_reason":"stop"}],
        "completion":{"head_sha":head,"finish_reason":"stop"},
        "rendered_review_answer":format!("HEAD: {}\nFILES READ: writer.txt:1\n{}", head.as_str().unwrap(),
            if unanswered { "" } else { "TEST-GAMING: no\nVERDICT: ACCEPT" })});
    let run = state.join("runs").join(id);
    fs::create_dir_all(&run).unwrap();
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    record
}
