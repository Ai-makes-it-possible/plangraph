use super::{plan_locations, plan_nginx};
use regex::{Captures, Regex};
use std::{
    ffi::OsStr,
    fs,
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// The line to print where `program` is missing, `None` where it starts. GitHub's images carry
/// nginx, so on a runner of theirs a missing one fails.
fn missing(program: &str, runner: Option<&OsStr>) -> Option<String> {
    let error = Command::new(program).arg("-v").output().err()?;
    assert_eq!(
        error.kind(),
        std::io::ErrorKind::NotFound,
        "{program}: {error}"
    );
    let line = format!("SKIP nginx test: {program} is not on PATH");
    assert!(
        runner != Some(OsStr::new("github-hosted")),
        "{program} is not on PATH, and a GitHub-hosted runner must not skip this test"
    );
    Some(line)
}

/// One nginx process that runs the example from a scratch folder until it is dropped.
struct Nginx {
    process: Child,
    socket: PathBuf,
}

impl Drop for Nginx {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Jumps into `@old`, which no request can name.
const PROBE: &str = "/probe-old";

/// The example with its served folder and password file moved below `root`.
fn rewritten(example: &str, root: &str) -> String {
    // Quoted, because the scratch folder has a space in its path; an argument keeps quotes it has.
    let bare = Regex::new(r"(\s)((?:/srv/plan|/etc/nginx/plan-page\.htpasswd)[^\s;]*)").unwrap();
    // The white space goes back as it was: a line break ends a comment.
    bare.replace_all(example, |found: &Captures| {
        format!("{}\"{}\"", &found[1], &found[2])
    })
    .replace("/srv/plan", &format!("{root}/plan"))
    .replace("/etc/nginx/plan-page.htpasswd", &format!("{root}/htpasswd"))
}

impl Nginx {
    /// Start the example in a server that is open to all, so each location must close itself.
    fn start(dir: &Path) -> Self {
        let root = dir.display();
        let example = rewritten(plan_nginx(), &root.to_string());
        let temp: String = ["client_body", "proxy", "fastcgi", "uwsgi", "scgi"]
            .map(|name| format!("{name}_temp_path \"{root}/{name}\";\n"))
            .concat();
        // Without a master process the kill in `drop` leaves no worker behind.
        fs::write(
            dir.join("nginx.conf"),
            format!(
                "daemon off; master_process off; pid \"{root}/nginx.pid\"; error_log stderr;\n\
                 events {{}}\nhttp {{\n{temp}access_log off;\nserver {{\n\
                 listen \"unix:{root}/http.sock\";\nsatisfy any; allow all;\n\
                 location = {PROBE} {{ try_files /none @old; }}\n{example}\n}}\n}}\n"
            ),
        )
        .unwrap();
        fs::write(dir.join("htpasswd"), "ok:{PLAIN}right\n").unwrap();
        let log = dir.join("error.log");
        let process = Command::new("nginx")
            .args(["-e", "stderr", "-p"])
            .arg(dir)
            .args(["-c", "nginx.conf"])
            .stderr(Stdio::from(fs::File::create(&log).unwrap()))
            .spawn()
            .unwrap();
        let mut nginx = Self {
            process,
            socket: dir.join("http.sock"),
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(&nginx.socket).is_err() {
            let exited = nginx.process.try_wait().unwrap();
            assert!(
                exited.is_none() && Instant::now() < deadline,
                "nginx did not start ({exited:?}): {}",
                fs::read_to_string(&log).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        nginx
    }

    /// Status, header lines and body of one request.
    fn ask(&self, path: &str, account: Option<&str>) -> (u16, String, String) {
        let mut stream = UnixStream::connect(&self.socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let login = account.map_or_else(String::new, |basic| {
            format!("Authorization: Basic {basic}\r\n")
        });
        write!(
            stream,
            "GET {path} HTTP/1.0\r\nHost: fixture\r\n{login}\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, head.into(), body.into())
    }
}

/// The value of the response header `name`.
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines()
        .filter_map(|line| line.split_once(": "))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// A file the right account gets: its text and its `Cache-Control`.
type Served = (&'static str, &'static str);

/// What a location answers: a redirect, or a file with the old page only and with a release.
#[derive(Clone, Copy)]
enum Answer {
    Refuse,
    Redirect(&'static str),
    File(Option<Served>, Option<Served>),
}

const OLD: Served = ("private old page", "private, no-store");
const INDEX: Served = ("private release page", "private, no-cache");
const DATA: Served = ("private release data", "private, no-cache");
const ASSET: Served = (
    "private release asset",
    "private, max-age=31536000, immutable",
);

/// One request per `location` header of the example.
const CASES: [(&str, &str, Answer); 7] = [
    ("= /plan", "/plan?item=a", Answer::Redirect("/?item=a")),
    ("= /plan/", "/plan/?item=a", Answer::Redirect("/?item=a")),
    ("= /", "/", Answer::File(Some(OLD), Some(INDEX))),
    ("@old", PROBE, Answer::File(Some(OLD), Some(OLD))),
    ("= /batches.json", "/batches.json", Answer::Refuse),
    ("/", "/plan.json", Answer::File(None, Some(DATA))),
    (
        "^~ /assets/",
        "/assets/app-0a1b.js",
        Answer::File(None, Some(ASSET)),
    ),
];

/// `ok:right`, then `ok:wrong` (wrong password) and `no:right` (wrong name).
const RIGHT: &str = "b2s6cmlnaHQ=";
const WRONG: [&str; 2] = ["b2s6d3Jvbmc=", "bm86cmlnaHQ="];

/// Ask for every case without an account, with wrong ones and with the right one.
fn ask_every_location(nginx: &Nginx, release: bool) {
    for (location, path, answer) in CASES {
        let at = format!("location {location}, GET {path}, release {release}");
        for account in [None, Some(WRONG[0]), Some(WRONG[1]), Some(RIGHT)] {
            let (status, head, body) = nginx.ask(path, account);
            let at = format!("{at}, account {account:?}");
            match answer {
                Answer::Refuse => {
                    assert_eq!(status, 403, "{at}");
                    assert!(!body.contains("private"), "{at}: {body}");
                }
                Answer::Redirect(to) => {
                    assert_eq!(status, 301, "{at}");
                    assert_eq!(header(&head, "Location"), Some(to), "{at}");
                    assert!(!body.contains("private"), "{at}: {body}");
                }
                Answer::File(..) if account != Some(RIGHT) => {
                    assert_eq!(status, 401, "{at}");
                    let challenge = header(&head, "WWW-Authenticate");
                    assert_eq!(challenge, Some(r#"Basic realm="plangraph""#), "{at}");
                    assert!(!body.contains("private"), "{at}: {body}");
                }
                Answer::File(old, new) => match if release { new } else { old } {
                    Some((text, cache)) => {
                        assert_eq!((status, body.as_str()), (200, text), "{at}");
                        assert_eq!(header(&head, "Cache-Control"), Some(cache), "{at}");
                    }
                    None => assert_eq!(status, 404, "{at}"),
                },
            }
        }
    }
}

/// Every location of the shipped example, asked over HTTP before and after the first release.
#[test]
fn a_real_nginx_asks_for_the_login_in_every_location_of_the_example() {
    let listed: Vec<_> = plan_locations(plan_nginx())
        .into_iter()
        .map(|location| location.header)
        .collect();
    for header in &listed {
        assert!(
            CASES.iter().any(|case| case.0 == header),
            "no request case for `location {header}`"
        );
    }
    assert_eq!(listed.len(), CASES.len(), "a case without a location");
    if let Some(line) = missing("nginx", std::env::var_os("RUNNER_ENVIRONMENT").as_deref()) {
        // Written past the capture of the test harness, so a passing run shows it.
        writeln!(std::io::stderr(), "{line}").unwrap();
        return;
    }
    // The space makes every unquoted path in the configuration fail.
    let dir = tempfile::Builder::new()
        .prefix("plan page ")
        .tempdir()
        .unwrap();
    let write = |path: &str, text: &str| {
        let file = dir.path().join("plan").join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    write("plan-cdn.html", OLD.0);
    let nginx = Nginx::start(dir.path());
    ask_every_location(&nginx, false);
    write("site/current/index.html", INDEX.0);
    write("site/current/plan.json", DATA.0);
    write("site/current/batches.json", DATA.0);
    write("site/current/assets/app-0a1b.js", ASSET.0);
    ask_every_location(&nginx, true);
}

/// GitHub's images carry nginx, so only there is a missing one a failure.
#[test]
fn a_missing_nginx_fails_only_on_a_github_hosted_runner() {
    let absent = "plangraph-no-such-nginx";
    let on = |runner: &'static str| Some(OsStr::new(runner));
    for runner in [None, on("self-hosted")] {
        let line = missing(absent, runner).unwrap();
        assert!(line.starts_with("SKIP nginx"), "{line}");
    }
    assert!(std::panic::catch_unwind(|| missing(absent, on("github-hosted"))).is_err());
    assert_eq!(missing("true", on("github-hosted")), None);
}

/// Quotes are put around a bare path only: nginx cannot read a doubled pair.
#[test]
fn a_rewritten_path_is_quoted_once() {
    let example = "root \"/srv/plan/a\";\nalias '/srv/plan/b/';\nroot /srv/plan;\n";
    let expected = "root \"/t t/plan/a\";\nalias '/t t/plan/b/';\nroot \"/t t/plan\";\n";
    assert_eq!(rewritten(example, "/t t"), expected);
    // The user file is moved and quoted in the same way.
    let shipped = "f /etc/nginx/plan-page.htpasswd;";
    let moved = ["/t t", "htpasswd"].join("/");
    assert_eq!(rewritten(shipped, "/t t"), format!("f \"{moved}\";"));
    // A path at the start of a line stays there, so a comment above it takes nothing in.
    let wrapped = "root # comment\n/srv/plan;\n";
    assert_eq!(
        rewritten(wrapped, "/t t"),
        "root # comment\n\"/t t/plan\";\n"
    );
}
