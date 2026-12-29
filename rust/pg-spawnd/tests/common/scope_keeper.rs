//! Synthetic HTTP Keeper for executable scope fixtures.
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    process::Command,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub struct Keeper {
    pub url: String,
    pub server: JoinHandle<Vec<String>>,
}

impl Keeper {
    pub fn serve(replies: Vec<(String, Value)>) -> Self {
        let count = replies.len();
        let mut replies = replies.into_iter();
        Self::respond(count, move |_| replies.next().unwrap())
    }

    pub fn respond(
        count: usize,
        mut reply: impl FnMut(&str) -> (String, Value) + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            (0..count)
                .map(|_| {
                    let deadline = Instant::now() + Duration::from_secs(12);
                    let mut stream = loop {
                        match listener.accept() {
                            Ok((stream, _)) => break stream,
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                            Err(error) => panic!("no Keeper request before fixture deadline: {error}"),
                        }
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    stream.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut reader = BufReader::new(&stream);
                    let mut request = String::new();
                    reader.read_line(&mut request).unwrap();
                    let mut authorized = false;
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                            break;
                        }
                        authorized |= line.trim_end() == "Authorization: Bearer fixture-access";
                        if let Some(raw) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                            length = raw.trim().parse::<u64>().unwrap();
                        }
                    }
                    assert!(authorized);
                    std::io::copy(&mut reader.take(length), &mut std::io::sink()).unwrap();
                    let (status, body) = reply(&request);
                    let body = body.to_string();
                    write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                    request
                })
                .collect()
        });
        Self { url, server }
    }

    pub fn configure(&self, command: &mut Command, root: &Path) {
        let credential = root.join("synthetic-access");
        fs::write(&credential, "fixture-access").unwrap();
        command
            .env("PG_URL", &self.url)
            .env("PG_TOKEN_FILE", credential);
    }
}
