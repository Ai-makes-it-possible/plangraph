//! Synthetic HTTP Keeper for executable scope fixtures.
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::Command,
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct Keeper {
    pub url: String,
    pub server: JoinHandle<Vec<String>>,
}

impl Keeper {
    pub fn serve(replies: Vec<(String, Value)>) -> Self {
        Self::delayed(
            replies
                .into_iter()
                .map(|(status, body)| (status, body, Duration::ZERO))
                .collect(),
        )
    }

    pub fn delayed(replies: Vec<(String, Value, Duration)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            replies
                .into_iter()
                .map(|(status, body, delay)| {
                    let (mut stream, _) = listener.accept().unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut reader = BufReader::new(&stream);
                    let mut request = String::new();
                    reader.read_line(&mut request).unwrap();
                    let mut authorized = false;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                            break;
                        }
                        authorized |= line.trim_end() == "Authorization: Bearer fixture-access";
                    }
                    assert!(authorized);
                    thread::sleep(delay);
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
