//! The server's error boundary over a real socket.
use super::super::{batch::invoke, batch::method, MethodDef, Object, Python, Raw};
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, start_daemon_without_serving,
};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

static RAISE: MethodDef = method(c"test_raise_at_connection", raise);

unsafe extern "C" fn raise(error: Raw, _: Raw) -> Raw {
    invoke(error, std::ptr::null_mut(), |py, error, _| {
        let class = error.attr("__class__")?;
        unsafe { (py.0.set_exception)(class.value, error.value) };
        Ok(None)
    })
}

struct Server<'py> {
    py: &'py Python,
    server: Object<'py>,
    journal: Object<'py>,
    port: u16,
}

impl<'py> Server<'py> {
    fn start(py: &'py Python) -> Self {
        start_daemon_without_serving(py);
        let journal = py.module("io").unwrap().method("StringIO", &[]).unwrap();
        py.module("sys").unwrap().set("stderr", &journal).unwrap();
        let none = py.module("builtins").unwrap().attr("None").unwrap();
        let config = py
            .module("types")
            .unwrap()
            .attr("SimpleNamespace")
            .unwrap()
            .call(&[], &[("db", &none), ("db_options", &py.dict().unwrap())])
            .unwrap();
        let store = py
            .module("types")
            .unwrap()
            .attr("SimpleNamespace")
            .unwrap()
            .call(&[], &[("conn", &none)])
            .unwrap();
        let address = py
            .arguments(&[&py.text("127.0.0.1").unwrap(), &py.int(0).unwrap()])
            .unwrap();
        let server = py
            .module("plangraph.keeper.api")
            .unwrap()
            .attr("KeeperHTTPServer")
            .unwrap()
            .call(&[&address, &store, &config], &[])
            .unwrap();
        let port = server
            .attr("server_address")
            .unwrap()
            .tuple_at(1)
            .unwrap()
            .decode_json()
            .unwrap();
        Self {
            py,
            server,
            journal,
            port,
        }
    }

    fn serve(&self) {
        let target = self.server.attr("serve_forever").unwrap();
        let thread = self
            .py
            .module("threading")
            .unwrap()
            .attr("Thread")
            .unwrap()
            .call(&[], &[("target", &target)])
            .unwrap();
        thread.method("start", &[]).unwrap();
    }

    fn journal(&self) -> String {
        let text = self.journal.method("getvalue", &[]).unwrap();
        self.py.decode(&text).unwrap()
    }

    /// Wait, with the interpreter free for the server's threads, until the journal holds `mark`.
    fn wait_for(&self, mark: &str) -> String {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let journal = self.journal();
            if journal.contains(mark) {
                return journal;
            }
            assert!(Instant::now() < end, "no {mark:?} in {journal:?}");
            self.py
                .native(|| std::thread::sleep(Duration::from_millis(20)));
        }
    }

    /// A whole request and its answer: the control that the server still serves.
    fn health(&self) -> String {
        let port = self.port;
        self.py.native(|| {
            let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
            client
                .write_all(b"GET /v1/health HTTP/1.1\r\nHost: k\r\nConnection: close\r\n\r\n")
                .unwrap();
            let mut answer = String::new();
            client.read_to_string(&mut answer).unwrap();
            answer
        })
    }

    fn stop(&self) {
        self.server.method("shutdown", &[]).unwrap();
        self.server.method("server_close", &[]).unwrap();
    }
}

/// Send half a request and reset the connection instead of closing it.
fn hang_up(port: u16) {
    let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
    client
        .write_all(b"GET /v1/snapshot?secret=1 HTTP/1.1\r\nHo")
        .unwrap();
    let linger = libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    // SAFETY: the descriptor is open, and the option reads one `linger`.
    let set = unsafe {
        libc::setsockopt(
            client.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_LINGER,
            std::ptr::addr_of!(linger).cast(),
            std::mem::size_of::<libc::linger>() as libc::socklen_t,
        )
    };
    assert_eq!(set, 0);
}

#[test]
fn a_client_that_resets_mid_request_costs_one_line_and_no_traceback() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_client_that_resets_mid_request_costs_one_line_and_no_traceback",
    ) else {
        return;
    };
    let server = Server::start(&py);
    // The reset is already waiting when the first connection is taken, as before `ready`.
    hang_up(server.port);
    server.serve();
    server.wait_for("client_hangup count=1\n");
    hang_up(server.port);
    server.wait_for("client_hangup count=2\n");
    let answer = server.health();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    server.stop();
    let journal = server.journal();
    assert_eq!(
        journal,
        "keeper: client_hangup count=1\nkeeper: client_hangup count=2\n"
    );
}

#[test]
fn another_failure_of_a_connection_keeps_its_traceback() {
    let Some(py) = interpreter_for(
        module_path!(),
        "another_failure_of_a_connection_keeps_its_traceback",
    ) else {
        return;
    };
    let server = Server::start(&py);
    server.serve();
    let builtins = py.module("builtins").unwrap();
    let message = py.text("fixture failure").unwrap();
    for (kind, counted) in [("RuntimeError", false), ("BrokenPipeError", true)] {
        let error = builtins.method(kind, &[&message]).unwrap();
        let failing = py.scoped_callable(&RAISE, &error).unwrap();
        server.server.set("finish_request", &failing).unwrap();
        let before = server.journal().len();
        let port = server.port;
        py.native(|| {
            let mut closed = Vec::new();
            let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let _ = client.read_to_end(&mut closed);
        });
        let mark = if counted {
            "client_hangup count="
        } else {
            "RuntimeError: fixture failure"
        };
        let journal = server.wait_for(mark);
        let added = &journal[before..];
        assert_eq!(added.contains("Traceback"), !counted, "{added}");
        assert_eq!(added.contains("client_hangup"), counted, "{added}");
    }
    server.stop();
}
