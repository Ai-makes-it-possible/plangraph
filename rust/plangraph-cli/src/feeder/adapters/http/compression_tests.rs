use super::*;
use flate2::{write::GzEncoder, Compression};
use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener},
    time::Duration,
};

/// The upgraded feeder reads both a legacy Keeper and a negotiated gzip response.
#[test]
fn snapshot_transport_reads_old_and_new_keepers() {
    let json = br#"{"items":[{"key":"demo:TASK"}]}"#;
    for gzip in [false, true] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let fixture = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut request = String::new();
            while reader.read_line(&mut request).unwrap() > 2 {}
            assert!(request.starts_with("GET /v1/snapshot?fmt=json "));
            assert!(request
                .to_ascii_lowercase()
                .lines()
                .any(|line| { line.starts_with("accept-encoding:") && line.contains("gzip") }));
            let (headers, body) = if gzip {
                let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
                encoder.write_all(json).unwrap();
                ("Content-Encoding: gzip\r\n", encoder.finish().unwrap())
            } else {
                ("", json.to_vec())
            };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\n{headers}Connection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let token = directory.path().join("token");
        fs::write(&token, "fixture-token").unwrap();
        let env = Env::from([
            ("PG_URL".into(), url),
            ("PG_TOKEN_FILE".into(), token.to_str().unwrap().into()),
        ]);
        let answer = Keeper { env: &env }.call_before(
            "snapshot?fmt=json",
            None,
            Some(Instant::now() + Duration::from_secs(20)),
        );
        fixture.join().unwrap();
        assert_eq!(answer.unwrap()["items"][0]["key"], "demo:TASK");
    }
}
