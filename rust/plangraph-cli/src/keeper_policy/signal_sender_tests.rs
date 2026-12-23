use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};

const CHILD: &str = "PG_SIGNAL_SENDER_TEST_CHILD";

/// Stands for the Keeper's own handler: it shuts the process down.
extern "C" fn stop(_: libc::c_int) {
    // SAFETY: _exit is async-signal-safe.
    unsafe { libc::_exit(0) }
}

#[test]
fn a_child_that_gets_sigterm_names_the_sender_and_then_stops() {
    if std::env::var_os(CHILD).is_some() {
        let handler: extern "C" fn(libc::c_int) = stop;
        // SAFETY: the handler only calls _exit; the line is written to the plain descriptor.
        unsafe {
            libc::signal(libc::SIGTERM, handler as usize);
            super::record_senders();
            // A forked child that is signalled ends by itself and leaves this process alone.
            let forked = libc::fork();
            if forked == 0 {
                libc::raise(libc::SIGTERM);
                libc::_exit(0);
            }
            let mut ended = 0;
            libc::waitpid(forked, &mut ended, 0);
            assert!(libc::WIFSIGNALED(ended), "{ended}");
            libc::write(1, b"waiting\n".as_ptr().cast(), 8);
        }
        std::thread::sleep(std::time::Duration::from_secs(30));
        panic!("no signal arrived");
    }
    let (_, module) = module_path!().split_once("::").unwrap();
    let selector = format!("{module}::a_child_that_gets_sigterm_names_the_sender_and_then_stops");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &selector, "--nocapture"])
        .env(CHILD, "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.ends_with("waiting\n") {
        line.clear();
        assert_ne!(output.read_line(&mut line).unwrap(), 0, "child ended early");
    }
    // A shell that signals and stays, as the sender whose command the line must name.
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
    let sender = format!(
        "keeper: SIGTERM from pid {} uid {uid}: sh -c kill -TERM",
        shell.id()
    );
    assert!(
        errors.lines().any(|line| line.starts_with(&sender)),
        "{errors}"
    );
    shell.wait().unwrap();
}
