use pg_worker_core::completion_receipt::{
    completion_id, CompletionBinding, CompletionReceipt, ReceiptError, SubjectKind,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use std::{fs, process::Command};

const DISPATCHER: &str = "dispatcher";

#[test]
fn completion_receipt_exact_session_rejects_legacy_alias() {
    let dir = tempfile::tempdir().unwrap();
    let status = dir.path().join("status.json");
    let inventory = dir.path().join("inventory.json");
    fs::write(&status, "{}").unwrap();
    fs::write(
        &inventory,
        r#"{"hosts":[{"host":"fixture","node_id":"node-fixture","key_id":"fixture-key","key_file":"bus.key"}],"agents":{"completion-broker-fixture":"fixture"}}"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["fleet-msg", "broker-read", "0"])
        .env("FLEET_MSG_HOST", "fixture")
        .env("FLEET_MSG_INVENTORY", inventory)
        .env("FLEET_MSG_STATUS_FILE", status)
        .env("FLEET_MSG_BROKER_ADDRESS", "completion-broker-fixture")
        .env("FLEET_MSG_BROKER_HOST", "fixture")
        .env_remove("FLEET_MSG_KEY")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("reserved completion broker address"),
        "{stderr}"
    );
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn binding(message_id: String, sequence: i64, entry: &[u8], text: &str) -> CompletionBinding {
    CompletionBinding {
        dispatcher: DISPATCHER.into(),
        incarnation: "primary".into(),
        kind: SubjectKind::Generation,
        version: 3,
        message_id,
        sequence,
        inbox_digest: digest(entry),
        event_digest: digest(text.as_bytes()),
    }
}

fn key(byte: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[byte; 32]).unwrap()
}

#[test]
fn completion_receipt_exact_session_rejects_mismatches() {
    let expected = binding(
        completion_id(DISPATCHER, "run-fixture", 3),
        10,
        b"entry",
        "event",
    );
    assert_ne!(
        expected.message_id,
        completion_id(DISPATCHER, "run-fixture", 4)
    );
    assert_ne!(completion_id("ab", "c", 3), completion_id("a", "bc", 3));
    let admitted = key(1);
    let public = admitted.public_key().as_ref();
    let receipt = CompletionReceipt::sign(expected.clone(), &admitted).unwrap();
    let text = receipt.to_text();
    let parsed = CompletionReceipt::parse(&text).unwrap();
    let id = receipt.transport_id();
    assert_eq!(parsed.message_id(), expected.message_id);
    assert_eq!(parsed.verify_settlement(&id, &expected, public), Ok(()));
    assert_eq!(
        parsed.verify_settlement(&expected.message_id, &expected, public),
        Err(ReceiptError::TransportId)
    );
    assert_eq!(
        CompletionReceipt::parse(&format!("{text}\n")),
        Err(ReceiptError::Encoding)
    );

    let wrong_key = CompletionReceipt::sign(expected.clone(), &key(2)).unwrap();
    assert_ne!(wrong_key.transport_id(), id);
    assert_eq!(
        wrong_key.verify_settlement(&wrong_key.transport_id(), &expected, public),
        Err(ReceiptError::Proof)
    );

    let mutations: [fn(&mut CompletionBinding); 8] = [
        |b| b.message_id = completion_id(DISPATCHER, "run-other", 3),
        |b| b.sequence += 1,
        |b| b.inbox_digest = digest(b"wrong entry"),
        |b| b.event_digest = digest(b"wrong event"),
        |b| b.dispatcher = "other-dispatcher".into(),
        |b| b.incarnation = "other-session".into(),
        |b| b.kind = SubjectKind::WaiterVersion,
        |b| b.version += 1,
    ];
    for mutate in mutations {
        let mut changed = expected.clone();
        mutate(&mut changed);
        let reply = CompletionReceipt::sign(changed, &admitted).unwrap();
        assert_eq!(
            reply.verify_settlement(&reply.transport_id(), &expected, public),
            Err(ReceiptError::Binding)
        );
    }
}

#[cfg(unix)]
#[path = "../../test_support/python.rs"]
mod test_python;

#[cfg(unix)]
mod live {
    use super::*;
    use postgres::{Client, NoTls};
    use serde_json::{json, Value};
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Output, Stdio};
    use std::time::{Duration, Instant};

    const HOST: &str = "fixture-host";
    const POSTER: &str = "completion-poster";
    const REPLY_POSTER: &str = "reply-poster";
    const PRIMARY: &str = "completion-broker-primary";
    const PEER: &str = "completion-broker-peer";
    const REPLY: &str = "completion-broker-replies";

    struct TestSchema {
        client: Client,
        name: String,
    }

    impl Drop for TestSchema {
        fn drop(&mut self) {
            if let Err(error) = self
                .client
                .batch_execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE", self.name))
            {
                eprintln!("drop disposable Keeper schema: {error}");
            }
        }
    }

    struct Keeper(Child);

    impl Drop for Keeper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    struct Fixture {
        _keeper: Keeper,
        _schema: TestSchema,
        dir: tempfile::TempDir,
    }

    fn decode(output: Output) -> Value {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn private_file(path: &Path, bytes: &[u8]) {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    impl Fixture {
        fn start() -> Option<Self> {
            let Ok(dsn) = std::env::var("PLANGRAPH_TEST_PG_DSN") else {
                eprintln!("SKIP live completion Keeper fixture: no PostgreSQL test DSN");
                return None;
            };
            let dir = tempfile::tempdir().unwrap();
            let schema = TestSchema {
                client: Client::connect(&dsn, NoTls).expect("connect to PostgreSQL fixture"),
                name: format!("receipt_{:016x}", getrandom::u64().unwrap()),
            };
            let config = dir.path().join("keeper.json");
            private_file(
                &config,
                json!({"db": "keeper.db", "pg_schema": schema.name})
                    .to_string()
                    .as_bytes(),
            );
            let admin = |args: &[&str]| {
                let output = test_python::command()
                    .args(["-m", "plangraph.keeper.cli", "--config"])
                    .arg(&config)
                    .arg("admin")
                    .args(args)
                    .env("PG_DSN", &dsn)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                String::from_utf8(output.stdout).unwrap()
            };
            admin(&["init"]);
            for name in [HOST, POSTER, REPLY_POSTER, PRIMARY, PEER] {
                let stdout = admin(&["add-principal", name, "--role", "worker"]);
                let token = stdout
                    .trim()
                    .strip_prefix(&format!("{name} token (shown once): "))
                    .expect("Keeper issued a dedicated fixture bearer");
                private_file(&dir.path().join(name), token.as_bytes());
            }

            let bus_key = dir.path().join("bus.key");
            let mut secret = [0; 32];
            getrandom::fill(&mut secret).unwrap();
            private_file(&bus_key, &secret);
            let mut inventory = json!({
                "hosts": [{ "host": HOST, "node_id": "fixture-node", "key_id": "fixture-key",
                            "key_file": bus_key }],
                "agents": {},
            });
            let keeper_inventory = dir.path().join("keeper-inventory.json");
            fs::write(&keeper_inventory, inventory.to_string()).unwrap();
            let ready = dir.path().join("ready.json");
            let mut keeper = Keeper(
                test_python::command()
                    .args(["-m", "plangraph.keeper.daemon", "--config"])
                    .arg(&config)
                    .args(["--host", "127.0.0.1", "--port", "0", "--ready-file"])
                    .arg(&ready)
                    .env("PG_DSN", &dsn)
                    .env("PLANGRAPH_BUS_INVENTORY", keeper_inventory)
                    .stdout(Stdio::null())
                    .spawn()
                    .unwrap(),
            );
            let deadline = Instant::now() + Duration::from_secs(15);
            let port = loop {
                if let Ok(bytes) = fs::read(&ready) {
                    break serde_json::from_slice::<Value>(&bytes).unwrap()["port"].clone();
                }
                assert!(
                    keeper.0.try_wait().unwrap().is_none(),
                    "Keeper exited before binding"
                );
                assert!(
                    Instant::now() < deadline,
                    "Keeper failed to publish the bound port"
                );
                std::thread::sleep(Duration::from_millis(20));
            };
            inventory["port"] = port;
            inventory["hosts"][0]["key_file"] = json!("bus.key");
            fs::write(dir.path().join("inventory.json"), inventory.to_string()).unwrap();
            fs::write(
                dir.path().join("status.json"),
                json!({
                    "Self": {"PublicKey": "fixture-node", "Online": true, "DNSName": "fixture"}
                })
                .to_string(),
            )
            .unwrap();
            Some(Self {
                _keeper: keeper,
                _schema: schema,
                dir,
            })
        }

        fn command(&self, principal: &str, recipient: &str) -> Command {
            let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
            command
                .arg("fleet-msg")
                .env("PG_TOKEN_FILE", self.dir.path().join(principal))
                .env("FLEET_MSG_HOST", HOST)
                .env(
                    "FLEET_MSG_INVENTORY",
                    self.dir.path().join("inventory.json"),
                )
                .env("FLEET_MSG_STATUS_FILE", self.dir.path().join("status.json"))
                .env("FLEET_MSG_BROKER_ADDRESS", recipient)
                .env("FLEET_MSG_BROKER_HOST", HOST)
                .env("FLEET_MSG_POST_PRINCIPAL", principal)
                .env_remove("FLEET_MSG_KEY")
                .env_remove("FLEET_MSG_WAKE");
            command
        }

        fn post(&self, principal: &str, recipient: &str, id: &str, text: &str) -> Value {
            let mut child = self
                .command(principal, recipient)
                .args(["broker-post", id])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
            decode(child.wait_with_output().unwrap())["row"].clone()
        }

        fn ack(&self, principal: &str, sequence: i64) -> Output {
            self.command(principal, PRIMARY)
                .args(["ack", &sequence.to_string()])
                .output()
                .unwrap()
        }

        fn read(&self, principal: &str, recipient: &str, since: i64) -> Vec<Value> {
            decode(
                self.command(principal, recipient)
                    .args(["broker-read", &since.to_string()])
                    .output()
                    .unwrap(),
            )["rows"]
                .as_array()
                .unwrap()
                .clone()
        }
    }

    fn inbox(root: &Path, recipient: &str, row: &Value, posted: &Value) -> Option<PathBuf> {
        let mut verified = row.clone();
        verified.as_object_mut().unwrap().remove("delivery");
        if row["to"] != recipient || verified != *posted {
            return None;
        }
        let id = row["msg_id"].as_str().unwrap();
        let path = root.join(format!("{recipient}-{id}.inbox"));
        let text = row["body"]["text"].as_str().unwrap();
        let event: Value = serde_json::from_str(text).unwrap();
        let mut pending = tempfile::NamedTempFile::new_in(root).unwrap();
        serde_json::to_writer(
            &mut pending,
            &json!({
                "recipient": recipient, "sequence": row["seq"], "message_id": id,
                "result_ref": event["result_ref"], "ack_pending": true
            }),
        )
        .unwrap();
        pending.as_file().sync_all().unwrap();
        match pending.persist_noclobber(&path) {
            Ok(_) => Some(path),
            Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => None,
            Err(err) => panic!("commit fixture inbox: {err}"),
        }
    }

    #[test]
    fn completion_receipt_exact_session() {
        let Some(fixture) = Fixture::start() else {
            return;
        };
        let id = completion_id(DISPATCHER, "run-fixture", 3);
        let text = json!({"result_ref": "owner-result-generation-3"}).to_string();
        let posted = fixture.post(POSTER, PRIMARY, &id, &text);
        let sequence = posted["seq"].as_i64().unwrap();
        let mut settled = None;
        let acked = decode(fixture.ack(PRIMARY, sequence));
        assert_eq!(acked["acked"][0]["delivery"], "confirmed");
        let page = fixture.read(PRIMARY, PRIMARY, sequence - 1);
        let row = &page[0];
        assert_eq!(row["delivery"], "confirmed");
        assert!(settled.is_none());
        assert!(!fixture
            .dir
            .path()
            .join(format!("{PRIMARY}-{id}.inbox"))
            .exists());

        let peer_page = fixture.read(PEER, PEER, sequence - 1);
        assert!(inbox(fixture.dir.path(), PEER, &peer_page[0], &posted).is_none());
        let path = inbox(fixture.dir.path(), PRIMARY, row, &posted).unwrap();
        assert!(inbox(fixture.dir.path(), PRIMARY, row, &posted).is_none());
        let expected = binding(id.clone(), sequence, &fs::read(path).unwrap(), &text);
        let key = super::key(1);
        let wrong = CompletionReceipt::sign(expected.clone(), &super::key(2)).unwrap();
        let valid = CompletionReceipt::sign(expected.clone(), &key).unwrap();
        assert_ne!(wrong.transport_id(), valid.transport_id());

        let mut reply_sequences = Vec::new();
        for proof in [&wrong, &valid, &wrong, &valid] {
            let sent = fixture.post(REPLY_POSTER, REPLY, &proof.transport_id(), &proof.to_text());
            reply_sequences.push(sent["seq"].as_i64().unwrap());
        }
        assert_ne!(reply_sequences[0], reply_sequences[1]);
        assert_eq!(reply_sequences[..2], reply_sequences[2..]);
        let replies = fixture.read(POSTER, REPLY, reply_sequences[0] - 1);
        assert_eq!(replies.len(), 2);
        for reply in replies {
            let proof = CompletionReceipt::parse(reply["body"]["text"].as_str().unwrap()).unwrap();
            assert_eq!(proof.message_id(), id);
            let verification = proof.verify_settlement(
                reply["msg_id"].as_str().unwrap(),
                &expected,
                key.public_key().as_ref(),
            );
            if reply["seq"] == reply_sequences[0] {
                assert_eq!(verification, Err(ReceiptError::Proof));
                assert!(settled.is_none());
            } else {
                verification.unwrap();
                assert!(settled.replace(proof).is_none());
            }
        }
        assert_eq!(settled, Some(valid));
        assert_eq!(fixture.post(POSTER, PRIMARY, &id, &text)["seq"], sequence);
    }

    #[test]
    fn completion_receipt_exact_session_rejects_unmapped_host() {
        let Some(fixture) = Fixture::start() else {
            return;
        };
        let id = completion_id(DISPATCHER, "run-separate", 3);
        let posted = fixture.post(POSTER, PRIMARY, &id, "separate event");
        let sequence = posted["seq"].as_i64().unwrap();
        let denied = fixture.ack(HOST, sequence);
        assert_eq!(denied.status.code(), Some(2));
        assert!(String::from_utf8(denied.stderr)
            .unwrap()
            .contains("refused: forbidden"));
        let page = fixture.read(PRIMARY, PRIMARY, sequence - 1);
        assert_eq!(page[0]["delivery"], "unconfirmed");
    }
}
