/// Run the subprocess fixture selected by the parent test.
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("witness") => println!("witness"),
        Some("fail") => std::process::exit(1),
        Some("sleep") => std::thread::sleep(std::time::Duration::from_secs(2)),
        Some("non-utf8") | Some("oversize") => {
            use std::io::Write;
            let bytes = if std::env::args().nth(1).as_deref() == Some("non-utf8") {
                vec![0xff]
            } else {
                vec![b'x'; 65537]
            };
            std::io::stdout().write_all(&bytes).unwrap();
        }
        #[cfg(target_os = "linux")]
        Some("cargo") => cargo(false),
        #[cfg(target_os = "linux")]
        Some("unreadable-cargo") => cargo(true),
        _ => {}
    }
}

/// Report the open build descriptor after the process leader has acquired its name.
#[cfg(target_os = "linux")]
fn cargo(unreadable: bool) {
    use std::{fs::File, io::Write, os::fd::AsRawFd};

    // SAFETY: the static name is NUL-terminated and this is the process leader.
    assert_eq!(
        unsafe { libc::prctl(libc::PR_SET_NAME, c"cargo".as_ptr()) },
        0
    );
    if unreadable {
        // SAFETY: PR_SET_DUMPABLE with 0 restricts reads of this fixture's proc paths.
        assert_eq!(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) }, 0);
    }
    let file = File::open(std::env::args_os().nth(2).expect("build output path")).unwrap();
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(&file.as_raw_fd().to_ne_bytes()).unwrap();
    stdout.flush().unwrap();
    let stdin = std::io::stdin();
    let mut fd = libc::pollfd {
        fd: stdin.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd points to one live pollfd and stdin remains open during the call.
    assert_eq!(
        unsafe { libc::poll(&mut fd, 1, 75_000) },
        1,
        "fixture stdin did not close"
    );
    assert_ne!(fd.revents & libc::POLLHUP, 0);
}
