//! Serve only the probe's artifacts and collect progress from the browser.

use serde_json::Value;
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    process::Child,
    time::{Duration, Instant},
};

const MAX_HEADER: u64 = 8192;
const MAX_REPORT: usize = 1024 * 1024;

pub(super) struct Server {
    listener: TcpListener,
    prefix: String,
    last: String,
    projects: u32,
    result: Option<Vec<String>>,
}

impl Server {
    /// Bind the loopback port and generate a fresh URL capability for this probe.
    pub(super) fn bind() -> io::Result<Self> {
        let mut random = [0_u8; 16];
        fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let prefix = random.iter().fold(String::from("/"), |mut prefix, byte| {
            use std::fmt::Write;
            write!(prefix, "{byte:02x}").expect("append to String");
            prefix
        });
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            prefix,
            last: "browser startup".into(),
            projects: 0,
            result: None,
        })
    }

    /// Use a private path on the ephemeral loopback port.
    pub(super) fn url(&self) -> io::Result<String> {
        Ok(format!(
            "http://{}{}/index.html",
            self.listener.local_addr()?,
            self.prefix
        ))
    }

    /// Serve the React fixture at the same directory mount as the deployed SPA.
    pub(super) fn next_url(&self) -> io::Result<String> {
        Ok(format!(
            "http://{}{}/next/",
            self.listener.local_addr()?,
            self.prefix
        ))
    }

    /// Wait for the result or report the last probe step seen before failure.
    pub(super) fn collect(
        &mut self,
        root: &Path,
        browser: &Child,
        limit: Option<Duration>,
        mut input: impl FnMut(&Value, Instant) -> io::Result<()>,
    ) -> io::Result<Vec<String>> {
        let started = Instant::now();
        loop {
            let budget =
                limit.unwrap_or_else(|| Duration::from_secs(60 + 15 * u64::from(self.projects)));
            let remaining = budget.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "browser probe timed out after {} s at {}",
                        budget.as_secs(),
                        self.last
                    ),
                ));
            }
            match self.listener.accept() {
                Ok((mut connection, _)) => {
                    self.request(root, &mut connection, started + budget, &mut input)?;
                    if let Some(result) = self.result.take() {
                        return Ok(result);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if browser_exited(browser)? {
                        return Err(io::Error::other(format!("browser exited at {}", self.last)));
                    }
                    std::thread::sleep(remaining.min(Duration::from_millis(10)));
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Dispatch exact relative paths and reject oversized or ambiguous requests.
    fn request(
        &mut self,
        root: &Path,
        connection: &mut TcpStream,
        end: Instant,
        dispatch: &mut impl FnMut(&Value, Instant) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut input = BufReader::new(Request {
            stream: connection,
            end: end.min(Instant::now() + Duration::from_millis(500)),
        });
        let mut headers = Vec::new();
        loop {
            let n = match input
                .by_ref()
                .take(MAX_HEADER.saturating_sub(headers.len() as u64))
                .read_until(b'\n', &mut headers)
            {
                Ok(n) => n,
                Err(error) if headers.starts_with(b"GET ") || headers.starts_with(b"POST ") => {
                    return Err(io::Error::other(format!(
                        "reading probe request headers: {error}"
                    )));
                }
                Err(_) => return Ok(()),
            };
            if n == 0 || headers.len() as u64 >= MAX_HEADER {
                return Ok(());
            }
            if headers.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let mut lines = std::str::from_utf8(&headers)
            .unwrap_or_default()
            .split("\r\n");
        let mut request = lines.next().unwrap_or_default().split_whitespace();
        let method = request.next().unwrap_or_default();
        let path = request
            .next()
            .and_then(|path| path.strip_prefix(&self.prefix))
            .and_then(|path| path.strip_prefix('/'));
        let path = match path.and_then(|path| path.strip_prefix("next/")) {
            Some("") => Some("index.html"),
            Some(file) => Some(file),
            None => path,
        };
        let reply = match (method, path) {
            ("GET", Some("index.html")) => Some((
                "text/html; charset=utf-8",
                fs::read(root.join("index.html"))?,
            )),
            ("GET", Some(path @ ("kg-export.json" | "plan.json" | "groups.json")))
                if root.join(path).is_file() =>
            {
                Some(("application/json", fs::read(root.join(path))?))
            }
            ("GET", Some(path)) if path.starts_with("assets/") => asset(root, path)?,
            ("GET", Some(path))
                if matches!(
                    path.split('?').next(),
                    Some(
                        "cytoscape.min.js"
                            | "elk.bundled.js"
                            | "lib/cytoscape.min.js"
                            | "lib/elk.bundled.js"
                    )
                ) =>
            {
                let asset = path.split('?').next().expect("asset path");
                Some(("text/javascript", fs::read(root.join(asset))?))
            }
            ("POST", Some(kind @ ("progress" | "result" | "input"))) => {
                let length = lines
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .filter(|length| *length <= MAX_REPORT)
                    .ok_or_else(|| io::Error::other(format!("invalid probe {kind} body length")))?;
                let mut body = vec![0; length];
                input.read_exact(&mut body).map_err(|error| {
                    io::Error::other(format!("reading probe {kind} body: {error}"))
                })?;
                let value: Value = serde_json::from_slice(&body).map_err(|error| {
                    io::Error::other(format!("malformed probe {kind}: {error}"))
                })?;
                if kind == "input" {
                    dispatch(&value, end)?;
                } else if kind == "result" {
                    self.result = Some(serde_json::from_value(value).map_err(|error| {
                        io::Error::other(format!("invalid probe result: {error}"))
                    })?);
                } else {
                    self.last = value["label"]
                        .as_str()
                        .unwrap_or("unknown step")
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .take(200)
                        .collect();
                    if let Some(count) = value["projects"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                    {
                        self.projects = count;
                    }
                }
                Some(("text/plain", Vec::new()))
            }
            _ => None,
        };
        let (status, mime, body) = match reply {
            Some((mime, body)) => ("200 OK", mime, body),
            None => ("404 Not Found", "text/plain", Vec::new()),
        };
        let mut connection = input.into_inner();
        connection.end = end;
        write!(
            connection,
            "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )?;
        connection
            .write_all(&body)
            .map_err(|error| io::Error::other(format!("writing probe response: {error}")))
    }
}

/// A hashed React asset is a single filename below the staged assets directory.
fn asset(root: &Path, path: &str) -> io::Result<Option<(&'static str, Vec<u8>)>> {
    let Some(name) = path.strip_prefix("assets/") else {
        return Ok(None);
    };
    if name.is_empty()
        || name.starts_with('.')
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Ok(None);
    }
    let mime = match name.rsplit_once('.').map(|(_, suffix)| suffix) {
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("woff2") => "font/woff2",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        _ => return Ok(None),
    };
    match fs::read(root.join(path)) {
        Ok(bytes) => Ok(Some((mime, bytes))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Keep the child's PID reserved until the browser owner signals its entire group.
fn browser_exited(child: &Child) -> io::Result<bool> {
    let mut status: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // The child remains waitable because WNOWAIT leaves it for the owner to reap.
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            child.id() as libc::id_t,
            &mut status,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result == 0 {
        Ok(unsafe { status.si_pid() } != 0)
    } else {
        Err(io::Error::last_os_error())
    }
}

struct Request<'a> {
    stream: &'a mut TcpStream,
    end: Instant,
}

impl Request<'_> {
    /// Limit each socket operation to the remainder of the same deadline.
    fn remaining(&self) -> io::Result<Duration> {
        let remaining = self.end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(remaining)
    }
}

impl Read for Request<'_> {
    /// Apply one deadline across all reads, even for a client sending partial requests.
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.remaining()?))?;
        self.stream.read(bytes)
    }
}

impl Write for Request<'_> {
    /// Apply the request deadline while sending the response.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
