//! Drive the installed result command with an inherited channel backed by the real owner wire.
use super::{frame, Fixture, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::CommandExt},
    },
    path::Path,
    process::{Child, Command, Output, Stdio},
};

/// Broker one checked query to the signed owner while the caller has no state or artifact.
pub(super) fn installed(fixture: &Fixture, run: &str, head: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command
        .args([
            "result",
            run,
            "--checked-item",
            "demo:CHECKED",
            "--checked-head",
            head,
        ])
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .env(
            "PLANGRAPH_SPAWN_STATE",
            fixture.root.path().join("empty-caller"),
        );
    let (child, broker) = enrolled(command);
    std::thread::scope(|scope| {
        let server = scope.spawn(|| respond(broker, fixture, run, head));
        let output = child.wait_with_output().unwrap();
        assert!(
            server.join().unwrap().is_ok(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    })
}

pub(super) fn mcp(fixture: &Fixture, socket: &Path, run: &str, head: &str) -> Value {
    use serde_json::json;
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command.args(["shim", "--socket"]).arg(socket);
    let (child, broker) = enrolled(command);
    let mut guard = super::common::ChildGuard { child };
    let mut input = guard.child.stdin.take().unwrap();
    let mut output = BufReader::new(guard.child.stdout.take().unwrap());
    std::thread::scope(|scope| {
        let server = scope.spawn(|| respond(broker, fixture, run, head));
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-03-26","capabilities":{},
                "clientInfo":{"name":"checked-result-test","version":"1"}
            }})
        )
        .unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let initialize: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(initialize["id"], 1);
        assert!(initialize["result"].is_object(), "{initialize}");
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
                "name":"plangraph_agent_result","arguments":{
                    "run_id":run,"checked_item":"demo:CHECKED","checked_head":head}
            }})
        )
        .unwrap();
        line.clear();
        output.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], 2);
        assert_eq!(response["result"]["isError"], false, "{response}");
        server.join().unwrap().unwrap();
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    })
}

fn enrolled(mut command: Command) -> (Child, UnixStream) {
    let (broker, inherited) = UnixStream::pair().unwrap();
    let fd = inherited.as_raw_fd();
    command
        .env("PLANGRAPH_RESULT_HANDLE", "3")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: the connected descriptor is alive through spawn and these child
    // file actions are async-signal-safe. Descriptor 3 is for this child only.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn().unwrap();
    drop(inherited);
    (child, broker)
}

fn respond(
    mut broker: UnixStream,
    fixture: &Fixture,
    run: &str,
    head: &str,
) -> std::io::Result<()> {
    broker.set_read_timeout(Some(std::time::Duration::from_secs(20)))?;
    let mut header = [0; 4];
    broker.read_exact(&mut header)?;
    let length = u32::from_be_bytes(header);
    assert!((1..=4096).contains(&length));
    let mut request = vec![0; length as usize];
    broker.read_exact(&mut request)?;
    let request: Value = serde_json::from_slice(&request).unwrap();
    assert_eq!(request["head"], head);
    assert_eq!(request["run_id"], run);
    assert_eq!(request["item_key"], "demo:CHECKED");
    let resolved = fixture.invoke_run(run, "resolve", Value::Null, head);
    let (header, _) = frame(&resolved);
    let reply = fixture.invoke_run(run, "fetch", header["attempt"].clone(), head);
    assert!(reply.status.success(), "owner refused checked result");
    broker.write_all(&reply.stdout)
}
