use crate::build_host;
use std::{env, path::Path, process::Command};

const REQUEST: &str = "PG_NATIVE_WRITER_FIXTURE_REQUEST";

pub(super) fn execute(request: &Path) {
    let host = request.with_extension("host");
    let mut command = Command::new(env::current_exe().unwrap());
    command.env_clear().env("HOME", &host);
    build_host::configure(
        &mut command,
        &host,
        "writer-fixture",
        Some(&host.join("mount")),
    );
    let output = command
        .env(REQUEST, request)
        .args([
            "--ignored",
            "--exact",
            "native_writer_host::request_fixture::execute_request",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore = "invoked by the native writer request fixture"]
fn execute_request() {
    if let Ok(request) = env::var(REQUEST) {
        super::execute(vec![request]).unwrap();
    }
}
