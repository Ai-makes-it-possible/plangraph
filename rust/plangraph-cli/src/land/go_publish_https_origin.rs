//! Disposable loopback TLS transport for the Git smart-HTTP test origin.
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(super) struct Origin {
    pub(super) url: String,
    server: Child,
    handler: Option<JoinHandle<()>>,
}

impl Origin {
    /// Start a disposable TLS transport around the same smart-HTTP backend used by Git servers.
    pub(super) fn start(root: &Path) -> Self {
        let cert = Command::new("openssl")
            .current_dir(root)
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "1",
                "-subj",
                "/CN=fixture",
                "-addext",
                "subjectAltName=IP:127.0.0.1",
                "-keyout",
                "fixture.key",
                "-out",
                "fixture.crt",
            ])
            .output()
            .unwrap();
        assert!(cert.status.success(), "{cert:?}");
        let address = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap();
        let mut server = Command::new("openssl")
            .current_dir(root)
            .args([
                "s_server",
                "-accept",
                &address.to_string(),
                "-quiet",
                "-ignore_unexpected_eof",
                "-cert",
                "fixture.crt",
                "-key",
                "fixture.key",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut reply = server.stdin.take().unwrap();
        let mut requests = BufReader::new(server.stdout.take().unwrap());
        let repo = root.to_owned();
        let handler = thread::spawn(move || {
            let mut request = String::new();
            while requests.read_line(&mut request).unwrap() != 0 {
                respond(&repo, request.trim_end(), &mut requests, &mut reply);
                request.clear();
            }
        });
        let mut origin = Self {
            url: format!("https://{address}/fixture.git"),
            server,
            handler: Some(handler),
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        while TcpStream::connect(address).is_err() {
            assert!(
                origin.server.try_wait().unwrap().is_none(),
                "TLS server exited"
            );
            assert!(Instant::now() < deadline, "TLS server did not listen");
            thread::sleep(Duration::from_millis(10));
        }
        origin
    }
}

impl Drop for Origin {
    /// Reap the transport even when a test assertion fails.
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        if let Err(error) = self.handler.take().unwrap().join() {
            if !thread::panicking() {
                std::panic::resume_unwind(error);
            }
        }
    }
}

/// Challenge unauthenticated requests and forward authorized commands to Git's CGI backend.
fn respond(root: &Path, request: &str, read: &mut impl BufRead, write: &mut impl Write) {
    let mut words = request.split_ascii_whitespace();
    let method = words.next().unwrap();
    let target = words.next().unwrap();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        assert_ne!(read.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }
    let length = headers
        .get("content-length")
        .map_or(0, |value| value.parse().unwrap());
    let mut body = vec![0; length];
    read.read_exact(&mut body).unwrap();
    let expected = format!("Basic {}", STANDARD.encode("fixture-user:fixture-password"));
    if headers.get("authorization") != Some(&expected) {
        write.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"fixture\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        return;
    }
    let mut cgi = pg_worker_core::git_test_support::command(root)
        .arg("http-backend")
        .env("GIT_PROJECT_ROOT", root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", method)
        .env("PATH_INFO", path)
        .env("QUERY_STRING", query)
        .env(
            "CONTENT_TYPE",
            headers.get("content-type").map_or("", String::as_str),
        )
        .env("CONTENT_LENGTH", length.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    cgi.stdin.take().unwrap().write_all(&body).unwrap();
    let output = cgi.wait_with_output().unwrap();
    assert!(output.status.success());
    let boundary = output
        .stdout
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .unwrap();
    let (headers, body) = output.stdout.split_at(boundary + 2);
    let body = &body[2..];
    write.write_all(b"HTTP/1.1 200 OK\r\n").unwrap();
    write.write_all(headers).unwrap();
    write!(
        write,
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    write.write_all(body).unwrap();
}
