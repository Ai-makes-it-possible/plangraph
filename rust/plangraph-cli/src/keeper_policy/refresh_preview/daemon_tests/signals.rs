/// A Keeper child that gets SIGTERM names its sender and then stops by its own handler. The
/// database and the HTTP server are stand-ins; the daemon's loop and handlers are the real ones.
#[test]
fn a_keeper_child_names_the_sender_of_its_sigterm_and_stops() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Command, Stdio};

    let name = "a_keeper_child_names_the_sender_of_its_sigterm_and_stops";
    let child_setting = "PG_KEEPER_BOOTSTRAP_TEST_CHILD";
    if std::env::var_os(child_setting).is_some() {
        crate::keeper_policy::signal_sender::record_senders();
        let py = super::test_support::interpreter_for(module_path!(), name).unwrap();
        assert_eq!(run_stand_in_keeper(&py), 0);
        return;
    }
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{module}::{name}"), "--nocapture"])
        .env(child_setting, "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("keeper-ready") {
        line.clear();
        if output.read_line(&mut line).unwrap() == 0 {
            let mut errors = String::new();
            child
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut errors)
                .unwrap();
            panic!("the Keeper ended before it was ready: {errors}");
        }
    }
    let mut shell = Command::new("sh")
        .args(["-c", &format!("kill -TERM {}; sleep 2", child.id())])
        .spawn()
        .unwrap();
    let status = child.wait().unwrap();
    let mut errors = String::new();
    child.stderr.unwrap().read_to_string(&mut errors).unwrap();
    assert!(status.success(), "{status:?} {errors}");
    // SAFETY: getuid takes no arguments.
    let uid = unsafe { libc::getuid() };
    let sender = format!("keeper: SIGTERM from pid {} uid {uid}: sh", shell.id());
    assert!(errors.lines().any(|line| line == sender), "{errors}");
    shell.wait().unwrap();
}

/// Run the real daemon over stand-ins for everything it would open.
fn run_stand_in_keeper(py: &Python) -> i32 {
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let mocks = py.module("unittest.mock").unwrap();
    let stand_in = || mocks.attr("MagicMock").unwrap().call(&[], &[]).unwrap();
    let daemon = py.module("plangraph.keeper.daemon").unwrap();
    for part in [
        "kdb",
        "_make_store",
        "write_loaded_state",
        "outage",
        "timing",
    ] {
        daemon.set(part, &stand_in()).unwrap();
    }
    let anchor = stand_in();
    let disabled = anchor.attr("enabled").unwrap();
    disabled
        .set("return_value", &builtins.attr("False").unwrap())
        .unwrap();
    daemon.set("anchor", &anchor).unwrap();
    let api = stand_in();
    let server = api.attr("make_server").unwrap();
    let server = server.attr("return_value").unwrap();
    for field in ["fatal_reason", "anchorer", "read_path"] {
        server.set(field, &none).unwrap();
    }
    daemon.set("api", &api).unwrap();
    let config = stand_in();
    config.set("backup_prune", &none).unwrap();
    let print = builtins.attr("print").unwrap();
    let ready = py
        .module("functools")
        .unwrap()
        .attr("partial")
        .unwrap()
        .call(
            &[&print, &py.text("keeper-ready").unwrap()],
            &[("flush", &builtins.attr("True").unwrap())],
        )
        .unwrap();
    py.call_daemon(&config, &ready).unwrap()
}
