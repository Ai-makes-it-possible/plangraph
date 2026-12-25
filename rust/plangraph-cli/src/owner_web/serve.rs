//! The doors: who reaches the service, and which request may write. Nothing behind them
//! checks the caller again.
use super::history::History;
use super::requests::Memory;
use super::rights::Who;
use super::store::{self, Action, Reply};
use super::Config;
use crate::fleet_msg::endpoint::Keeper;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{HeaderMap, CACHE_CONTROL, CONTENT_TYPE, HOST, ORIGIN};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::Instant;

const HEADER_MAX: usize = 8 * 1024;
const BODY_MAX: usize = 8 * 1024;
const READ_LIMIT: Duration = Duration::from_secs(10);
const REQUEST_LIMIT: Duration = Duration::from_secs(15);
/// The part of the request limit kept back to send the answer after the last keeper call.
const SEND_TIME: Duration = Duration::from_secs(1);
/// Every path that is answered, and what it asks for. The login proxy has to pass exactly
/// these: `deploy/keeper-proxy/README.md` asks its owner for them.
const ROUTES: [(&str, Action); 8] = [
    ("/next/api/state", Action::State),
    ("/next/api/history", Action::History),
    ("/next/api/answer", Action::Answer),
    ("/next/api/order", Action::Order),
    ("/next/api/undo", Action::Undo),
    ("/next/api/later", Action::Later),
    ("/next/api/more", Action::More),
    ("/next/api/profile", Action::Profile),
];

/// A read is a GET, a write a POST.
fn method_of(action: Action) -> Method {
    match action {
        Action::State | Action::History => Method::GET,
        _ => Method::POST,
    }
}

struct Service {
    config: Config,
    keeper: Keeper,
    /// One write at a time, so a repeat never runs beside the request it repeats.
    writes: Arc<Mutex<()>>,
    memory: Memory,
}

/// Listen on the configured socket. The peer check, not the file mode, admits the sidecar,
/// whose worker runs as another user.
pub fn bind(config: &Config) -> Result<UnixListener, String> {
    let path = &config.socket;
    let failed = |what: &str, error: std::io::Error| format!("{what} the socket: {error}");
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| failed("cannot create the folder of", e))?;
    }
    match std::fs::symlink_metadata(path) {
        Ok(old) if old.file_type().is_socket() => {
            std::fs::remove_file(path).map_err(|e| failed("cannot replace", e))?
        }
        Ok(_) => return Err("the socket path holds something else than a socket".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(failed("cannot inspect", error)),
    }
    let listener = UnixListener::bind(path).map_err(|e| failed("cannot bind", e))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))
        .and_then(|()| listener.set_nonblocking(true))
        .map_err(|e| failed("cannot open", e))?;
    Ok(listener)
}

/// Serve until the process ends. `allow_peer` decides by user id who may send a byte.
pub fn serve(
    listener: UnixListener,
    config: Config,
    allow_peer: impl Fn(u32) -> bool,
) -> Result<(), String> {
    let keeper = Keeper::direct(&config.keeper_url, &config.token);
    let memory = Memory::new(History::new(Keeper::direct(
        &config.keeper_url,
        &config.token,
    )));
    let writes = Arc::default();
    let service = Arc::new(Service {
        config,
        keeper,
        writes,
        memory,
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let listener = tokio::net::UnixListener::from_std(listener).map_err(|e| e.to_string())?;
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(error) => {
                    eprintln!("owner-web: accept failed: {error}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            if !stream.peer_cred().is_ok_and(|peer| allow_peer(peer.uid())) {
                eprintln!("owner-web: closed a peer that is not the proxy");
                continue;
            }
            tokio::spawn(connection(service.clone(), stream));
        }
    })
}

/// One request per connection, so the time limits count from here.
async fn connection(service: Arc<Service>, stream: tokio::net::UnixStream) {
    let started = Instant::now();
    let handler = service_fn(move |request| {
        let service = service.clone();
        async move { Ok::<_, Infallible>(respond(service, request, started).await) }
    });
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(READ_LIMIT)
        .max_buf_size(HEADER_MAX)
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), handler);
    let _ = tokio::time::timeout(REQUEST_LIMIT, connection).await;
}

async fn respond(
    service: Arc<Service>,
    request: Request<Incoming>,
    started: Instant,
) -> Response<Full<Bytes>> {
    let (head, body) = request.into_parts();
    let body = Limited::new(body, BODY_MAX).collect();
    let body = match tokio::time::timeout_at(started + READ_LIMIT, body).await {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(_)) => return send(store::refuse(413, "the request is too large")),
        Err(_) => return send(store::refuse(408, "the request was not read in time")),
    };
    let (who, login, action) = match admit(
        &service.config,
        &head.method,
        head.uri.path(),
        &head.headers,
    ) {
        Ok(admitted) => admitted,
        Err((status, cause)) => {
            // The caller learns less than the journal; neither sees a header value.
            eprintln!("owner-web: refused: {cause}");
            let reason = match status {
                404 => "unknown path",
                405 => "method not allowed",
                _ => "not allowed",
            };
            return send(store::refuse(status, reason));
        }
    };
    // The work ends before the connection does, so a blocked worker still gets an answer.
    let limit = started + REQUEST_LIMIT - SEND_TIME;
    let deadline = limit.into_std();
    let reads = matches!(action, Action::State | Action::History);
    let writes = (!reads).then(|| service.writes.clone());
    let work = move || {
        store::handle(
            &service.config,
            &service.keeper,
            &service.memory,
            deadline,
            (&who, &login),
            action,
            &body,
        )
    };
    send(in_turn(writes, limit, work).await)
}

/// Run `work` on a worker, a write after the writes before it. The turn is the worker's
/// until it ends, also when its caller was already told `unknown`; a panic frees it.
async fn in_turn(
    writes: Option<Arc<Mutex<()>>>,
    limit: Instant,
    work: impl FnOnce() -> Reply + Send + 'static,
) -> Reply {
    let turn = match writes {
        Some(writes) => match tokio::time::timeout_at(limit, writes.lock_owned()).await {
            Ok(turn) => Some(turn),
            Err(_) => return store::unknown(),
        },
        None => None,
    };
    let work = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        work()
    });
    answer_by(limit, work).await
}

/// The worker's answer, or `unknown` when it has not ended by `limit`; it may still write.
async fn answer_by(limit: Instant, work: JoinHandle<Reply>) -> Reply {
    match tokio::time::timeout_at(limit, work).await {
        Ok(Ok(reply)) => reply,
        _ => store::unknown(),
    }
}

/// The one value of a header; `None` when it is absent, repeated or unreadable.
fn one(headers: &HeaderMap, name: impl hyper::header::AsHeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok()
}

/// E2 for every request, then E3 for a write. `Ok` names who asks, the login and what for.
fn admit(
    config: &Config,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
) -> Result<(Who, String, Action), (u16, &'static str)> {
    if one(headers, HOST) != Some(config.authority()) {
        return Err((403, "the host is not the host of the page"));
    }
    let login = one(headers, "remote-user")
        .filter(|login| !login.is_empty())
        .ok_or((401, "no single login"))?;
    let who = config.who(login);
    let action = ROUTES.iter().find(|(route, _)| *route == path);
    let action = action.ok_or((404, "unknown path"))?.1;
    let expected = method_of(action);
    if *method != expected {
        return Err((405, "wrong method"));
    }
    if expected == Method::POST {
        let may = match who {
            Who::Owner => true,
            Who::Test(_) => action == Action::Answer,
            Who::Reader(_) => action == Action::Profile,
            Who::Other => false,
        };
        if !may {
            return Err((403, "the login may not write this"));
        }
        // The page names the login it made the write for; the proxy's session may be another one by now.
        if one(headers, "plangraph-login") != Some(login) {
            return Err((403, "the write was made for another login"));
        }
        if one(headers, ORIGIN) != Some(config.origin.as_str()) {
            return Err((403, "the origin is not the page's"));
        }
        if headers.contains_key("sec-fetch-site")
            && one(headers, "sec-fetch-site") != Some("same-origin")
        {
            return Err((403, "the request is not from the same origin"));
        }
        if !one(headers, CONTENT_TYPE)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("application/json"))
        {
            return Err((403, "the content is not JSON"));
        }
    }
    Ok((who, login.to_owned(), action))
}

fn send(Reply(status, body): Reply) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(body.to_string())));
    *response.status_mut() =
        hyper::StatusCode::from_u16(status).expect("a status code of this service");
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, "application/json".parse().expect("a header"));
    headers.insert(CACHE_CONTROL, "no-store".parse().expect("a header"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn a_write_waits_for_the_worker_before_it_and_a_panic_frees_the_turn() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let writes = Arc::new(Mutex::new(()));
            let soon = || Instant::now() + Duration::from_millis(100);
            let later = || Instant::now() + Duration::from_secs(5);
            let (release, blocked) = std::sync::mpsc::channel::<()>();
            let first = in_turn(Some(writes.clone()), soon(), move || {
                let _ = blocked.recv_timeout(Duration::from_secs(5));
                store::refuse(200, "first")
            });
            assert_eq!(first.await.0, 504);
            // Its caller has the answer; the worker still has the turn.
            let ran = Arc::new(AtomicBool::new(false));
            let seen = ran.clone();
            let second = in_turn(Some(writes.clone()), soon(), move || {
                seen.store(true, Ordering::SeqCst);
                store::refuse(200, "second")
            });
            assert_eq!((second.await.0, ran.load(Ordering::SeqCst)), (504, false));
            release.send(()).unwrap();
            let dies = in_turn(Some(writes.clone()), later(), || panic!("a worker dies"));
            assert_eq!(dies.await.0, 504);
            let next = in_turn(Some(writes), later(), || store::refuse(200, "next"));
            assert_eq!(next.await.0, 200);
        });
    }

    /// The routes that one list of the proxy's README names: what stands between backquotes
    /// after `from`, which the text has once, and before `to`. `None` when there is no such list,
    /// or when more than commas and "and" stands between the routes.
    fn listed(readme: &str, from: &str, to: &str) -> Option<Vec<String>> {
        let (_, after) = readme.split_once(from)?;
        if after.contains(from) {
            return None;
        }
        let (list, _) = after.split_once(to)?;
        let mut routes = Vec::new();
        for (nth, piece) in list.split('`').enumerate() {
            if nth % 2 == 1 {
                routes.push(piece.to_owned());
            } else if !matches!(piece.trim(), "" | "," | "and") {
                return None;
            }
        }
        routes.sort();
        Some(routes)
    }

    /// Where the list of the request to the proxy's owner starts and ends.
    const ASKED: (&str, &str) = ("- Send exactly", "to the sidecar");
    /// The same of the list of the live checks.
    const CHECKED: (&str, &str) = (
        "Live checks after the step. The routes are",
        ". Each of the writes",
    );

    /// The login proxy is not ours to change: its owner is asked for the routes by name, and
    /// checks them by name, so each of the two lists names every route of the service and no
    /// other.
    #[test]
    fn the_login_proxy_is_asked_for_and_checked_on_exactly_the_routes_of_the_service() {
        let readme = include_str!("../../../../deploy/keeper-proxy/README.md");
        let mut routes: Vec<String> = ROUTES
            .iter()
            .map(|(path, action)| format!("{} {path}", method_of(*action)))
            .collect();
        routes.sort();
        for (from, to) in [ASKED, CHECKED] {
            let read = |text: &str| listed(text, from, to);
            assert_eq!(read(readme).as_ref(), Some(&routes), "after {from:?}");
            let start = readme.find(from).unwrap();
            let (head, list) = readme.split_at(start);
            let route = "`POST /next/api/more`";
            // Left out of the list and only mentioned after it, in the same part.
            let elsewhere = list.replacen(route, "", 1);
            let elsewhere = elsewhere.replacen(to, &format!("{to}. Also {route}"), 1);
            let elsewhere = format!("{head}{elsewhere}");
            // One more method on the list.
            let extra = list.replacen(route, &format!("{route}, `DELETE /next/api/more`"), 1);
            let extra = format!("{head}{extra}");
            let passes = |text: &str| read(text).as_ref() == Some(&routes);
            assert_eq!(
                (passes(&elsewhere), passes(&extra)),
                (false, false),
                "left out and named elsewhere, one method too many: after {from:?}"
            );
        }
    }

    #[test]
    fn a_blocked_worker_ends_in_unknown() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        let reply = runtime.block_on(async {
            let work = tokio::task::spawn_blocking(move || {
                let _ = blocked.recv_timeout(Duration::from_secs(5));
                store::refuse(200, "late")
            });
            answer_by(Instant::now() + Duration::from_millis(50), work).await
        });
        drop(release);
        assert_eq!(
            (reply.0, reply.1),
            (504, json!({"saved": false, "unknown": true}))
        );
    }
}
