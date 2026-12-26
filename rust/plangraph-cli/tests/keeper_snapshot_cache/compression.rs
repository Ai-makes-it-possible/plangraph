//! Verify wire negotiation on the real authenticated snapshot route.
use super::{run, Fixture};
use flate2::read::GzDecoder;
use std::{
    io::{Read, Write},
    net::TcpStream,
    time::Duration,
};

case!(
    /// An old reader gets identity, gzip readers share a generation, and refusals stay plain.
    keeper_snapshot_cache_negotiates_gzip,
    |f| {
        f.start(30.0);
        f.seed(false);
        let token = f.token("reader");
        let mut requests = 0;
        for route in ["snapshot", "snapshot?fmt=text", "snapshot?fields=title"] {
            let (headers, plain) = wire(f, route, &token, "");
            assert!(headers.starts_with("http/1.1 200") || headers.starts_with("http/1.0 200"));
            assert!(headers.contains("vary: accept-encoding\r\n"), "{headers}");
            assert!(!headers.contains("content-encoding:"));
            let (headers, gzip) = wire(f, route, &token, "Accept-Encoding: br, GZip;q=0.5\r\n");
            assert!(headers.contains("content-encoding: gzip\r\n"), "{headers}");
            assert!(headers.contains("vary: accept-encoding\r\n"), "{headers}");
            assert!(headers.contains(&format!("content-length: {}\r\n", gzip.len())));
            let mut decoded = Vec::new();
            GzDecoder::new(gzip.as_slice())
                .read_to_end(&mut decoded)
                .unwrap();
            assert_eq!(decoded, plain);
            let (_, again) = wire(f, route, &token, "Accept-Encoding: gzip\r\n");
            assert_eq!(again, gzip);
            let (refused, identity) = wire(
                f,
                route,
                &token,
                "Accept-Encoding: *;q=1\r\nAccept-Encoding: gzip;q=0\r\n",
            );
            assert!(!refused.contains("content-encoding:"));
            assert_eq!(identity, plain);
            requests += 4;
            let records = f.journal.records("snapshot_serve_timing", requests);
            for record in &records[requests - 4..requests] {
                assert!(record.contains("hold_ms=0"), "{record}");
            }
            for record in &records[requests - 3..requests - 1] {
                assert!(record.ends_with(&format!("bytes={} encoding=gzip", gzip.len())));
            }
            assert!(records[requests - 1]
                .ends_with(&format!("bytes={} encoding=identity", plain.len())));
        }
        let (headers, _) = wire(f, "snapshot?max_age=0", &token, "Accept-Encoding: gzip\r\n");
        assert!(headers.contains(" 400 "));
        assert!(!headers.contains("content-encoding:"));
        f.publish().unwrap();
        f.verify().unwrap();
    }
);

/// Read the wire body without an HTTP client's transparent decompression.
fn wire(f: &Fixture, route: &str, token: &str, accept: &str) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(f.endpoint.strip_prefix("http://").unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    write!(
        stream,
        "GET /v1/{route} HTTP/1.1\r\nHost: fixture.invalid\r\nAuthorization: Bearer {token}\r\n{accept}Connection: close\r\n\r\n"
    )
    .unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let end = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap()
        + 4;
    (
        std::str::from_utf8(&raw[..end])
            .unwrap()
            .to_ascii_lowercase(),
        raw[end..].to_vec(),
    )
}
