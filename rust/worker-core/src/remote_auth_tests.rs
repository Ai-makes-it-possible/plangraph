use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};

const VALUE: &str = "ghs_fixture_value";

fn isolated(command: &mut Command, home: &Path, global: &Path) {
    for name in [
        "http_proxy",
        "https_proxy",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
    ] {
        command.env_remove(name);
    }
    crate::git_test_support::configure(command, home);
    command.env("GIT_CONFIG_GLOBAL", global);
}

fn fill(auth: &RemoteAuth, host: &str, path: &str) -> Output {
    let repo = tempfile::tempdir().unwrap();
    let mut command = git_command(repo.path(), Some(auth));
    command.args(["credential", "fill"]);
    assert!(command
        .get_args()
        .all(|arg| !arg.to_string_lossy().contains(VALUE)));
    isolated(&mut command, repo.path(), Path::new("/dev/null"));
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = format!("protocol=https\nhost={host}\npath={path}\n\n");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn the_helper_answers_for_the_one_address_only() {
    let address = TokenAddress::parse("https://forge.invalid/owner/name.git").unwrap();
    let auth = RemoteAuth::new(VALUE.into(), address);
    let asked = |host: &str, path: &str| fill(&auth, host, path);
    let own =
        String::from_utf8_lossy(&asked("forge.invalid", "owner/name.git").stdout).into_owned();
    assert!(own.contains("username=x-access-token"), "{own}");
    assert!(own.contains(&format!("password={VALUE}")), "{own}");
    for other in ["owner/other.git", "owner/name", "other/name.git"] {
        let out = asked("forge.invalid", other);
        let text = format!("{out:?}");
        assert!(!text.contains(VALUE), "{other}: {text}");
    }
}

#[test]
fn the_default_port_is_no_part_of_an_address() {
    let address = TokenAddress::parse("https://Forge.invalid:443/owner/name.git").unwrap();
    assert_eq!(address.host(), "Forge.invalid");
    let auth = RemoteAuth::new(VALUE.into(), address);
    for host in ["Forge.invalid:443", "Forge.invalid"] {
        let out = String::from_utf8_lossy(&fill(&auth, host, "owner/name.git").stdout).into_owned();
        assert!(out.contains(&format!("password={VALUE}")), "{host}: {out}");
    }
    let other = fill(&auth, "Forge.invalid:8443", "owner/name.git");
    assert!(!format!("{other:?}").contains(VALUE), "{other:?}");
}

#[test]
fn an_address_is_one_https_owner_and_name() {
    let address = TokenAddress::parse("https://Forge.invalid:8443/Owner/Name.git").unwrap();
    assert_eq!(address.host(), "Forge.invalid:8443");
    assert_eq!(address.repository(), ("Owner", "Name"));
    let user = format!("git{}", '@');
    for bad in [
        "http://forge.invalid/owner/name".to_string(),
        format!("https://{user}forge.invalid/owner/name"),
        format!("{user}forge.invalid:owner/name"),
        "https://forge.invalid/owner".to_string(),
        "https://forge.invalid/a/b/c".to_string(),
        "https://forge.invalid/owner/name/".to_string(),
        "https://forge.invalid/owner/na%6de".to_string(),
        "https://forge.invalid/owner/name?x".to_string(),
    ] {
        assert_eq!(TokenAddress::parse(&bad), None, "{bad}");
    }
}

#[test]
fn debug_and_redacted_text_never_show_the_value() {
    let address = TokenAddress::parse("https://forge.invalid/owner/name").unwrap();
    let auth = RemoteAuth::new(VALUE.into(), address);
    assert_eq!(format!("{auth:?}"), "RemoteAuth(redacted)");
    assert_eq!(
        auth.redact(&format!("remote: {VALUE} no")),
        "remote: *** no"
    );
    let plain = git_command(Path::new("."), None);
    assert_eq!(plain.get_envs().count(), 0);
}

/// A server that asks for a password and records each request's line and headers.
fn challenge() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let store = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                request.push_str(&line);
            }
            let status = if request.contains("Authorization: ") {
                "404 Not Found"
            } else {
                "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"fixture\""
            };
            store.lock().unwrap().push(request);
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        }
    });
    (host, seen)
}

/// Real Git against a loopback server, with a user file that binds its own helper and headers to
/// the host and to the exact repository.
#[test]
fn host_bound_helpers_and_headers_are_dropped_for_the_authenticated_call() {
    let dir = tempfile::tempdir().unwrap();
    let (host, seen) = challenge();
    let global = dir.path().join("global");
    std::fs::write(
        &global,
        format!(
            "[credential \"http://{host}\"]\n\thelper = \"!f() {{ echo username=stale; echo password=stale; }}; f\"\n\
             [http \"http://{host}/\"]\n\textraheader = X-Stale: of-the-host\n\
             [http \"http://{host}/owner/name.git\"]\n\textraheader = X-Stale: of-the-repository\n"
        ),
    )
    .unwrap();
    let address = TokenAddress {
        protocol: "http",
        host: host.clone(),
        path: "owner/name.git".into(),
    };
    let auth = RemoteAuth::new(VALUE.into(), address);
    let ls_remote = |url: &str| {
        let mut command = git_command(dir.path(), Some(&auth));
        command.args(["ls-remote", url]);
        isolated(&mut command, dir.path(), &global);
        assert!(!command.output().unwrap().status.success());
        std::mem::take(&mut *seen.lock().unwrap())
    };
    let basic = format!(
        "Basic {}",
        STANDARD.encode(format!("x-access-token:{VALUE}"))
    );
    let own = ls_remote(&format!("http://{host}/owner/name.git"));
    assert!(own.iter().any(|r| r.contains(&basic)), "{own:?}");
    assert!(!own.iter().any(|r| r.contains("X-Stale")), "{own:?}");
    let other = ls_remote(&format!("http://{host}/owner/other.git"));
    assert!(!other.is_empty());
    assert!(!other.iter().any(|r| r.contains(&basic)), "{other:?}");
}
