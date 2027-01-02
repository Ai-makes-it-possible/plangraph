//! The doors: who reaches the service, and which request may write. Nothing behind them
//! checks the caller again.
use super::deliver::{Delivery, TICK};
use super::history::History;
use super::notice;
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
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::Instant;

const HEADER_MAX: usize = 8 * 1024;
const BODY_MAX: usize = 8 * 1024;
const READ_LIMIT: Duration = Duration::from_secs(10);
const REQUEST_LIMIT: Duration = Duration::from_secs(15);
const LOGIN_HEADER: &str = "plangraph-login";
const PROFILE_NOT_READY: &str = "profile not set up yet";
/// The part of the request limit kept back to send the answer after the last keeper call.
const SEND_TIME: Duration = Duration::from_secs(1);
/// Every path that is answered, and what it asks for. The login proxy has to pass exactly
/// these: `deploy/keeper-proxy/README.md` asks its owner for them.
const ROUTES: [(&str, Action); 9] = [
    ("/next/api/state", Action::State),
    ("/next/api/history", Action::History),
    ("/next/api/answer", Action::Answer),
    ("/next/api/order", Action::Order),
    ("/next/api/undo", Action::Undo),
    ("/next/api/later", Action::Later),
    ("/next/api/more", Action::More),
    ("/next/api/profile", Action::Profile),
    (super::settings::ROUTE, Action::Setting),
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
    delivery: Option<Arc<Delivery>>,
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

/// Start the installed service, admitting only its configured proxy user.
pub(super) fn start(home: &Path, file: &Path) -> Result<(), String> {
    let config = Config::load(file, home)?;
    config.check_proxy_uid()?;
    let proxy = config.proxy_uid;
    let listener = bind(&config)?;
    serve_with_fallback(
        listener,
        config,
        move |uid| uid == proxy,
        || Some(crate::pass::default_folder(home)),
    )
}

/// Serve until the process ends. `allow_peer` decides by user id who may send a byte.
pub fn serve(
    listener: UnixListener,
    config: Config,
    allow_peer: impl Fn(u32) -> bool,
) -> Result<(), String> {
    serve_with_fallback(listener, config, allow_peer, || None)
}

/// Probe the explicit setting while continuing delivery with its existing CLI fallback.
fn serve_with_fallback(
    listener: UnixListener,
    mut config: Config,
    allow_peer: impl Fn(u32) -> bool,
    fallback: impl FnOnce() -> Option<PathBuf>,
) -> Result<(), String> {
    let keeper = Keeper::direct(&config.keeper_url, &config.token);
    let memory = Memory::new(History::new(Keeper::direct(
        &config.keeper_url,
        &config.token,
    )));
    let writes = Arc::default();
    let pass_dir = config.pass_dir.clone();
    if config.pass_dir.is_none() {
        config.pass_dir = fallback();
    }
    let delivery = Delivery::new(&config).map(Arc::new);
    let mut previous = None;
    if let Some(delivery) = delivery.clone() {
        // A thread of its own: a round waits for the Keeper and the files, and no request does.
        let overseer = config.overseer_role.clone();
        std::thread::spawn(move || {
            let status = || notice::status(pass_dir.as_deref(), &overseer);
            first_delivery_tick(
                chrono::Utc::now,
                || status().note(&mut previous),
                |now| delivery.tick(now),
            );
            loop {
                status().note(&mut previous);
                std::thread::sleep(TICK);
                delivery.tick(chrono::Utc::now());
            }
        });
    } else {
        notice::status(pass_dir.as_deref(), &config.overseer_role).note(&mut previous);
    }
    let service = Arc::new(Service {
        config,
        keeper,
        writes,
        memory,
        delivery,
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

/// Anchor a new ledger before the probe, so answers that mature during it remain eligible.
fn first_delivery_tick(
    now: impl FnOnce() -> chrono::DateTime<chrono::Utc>,
    probe: impl FnOnce(),
    tick: impl FnOnce(chrono::DateTime<chrono::Utc>),
) {
    let started = now();
    probe();
    tick(started);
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

/// Admit the request and run its work. A successful state read reports header presence; to
/// the owner it and a saved answer say how far the answer got.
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
            let reason = match (status, cause) {
                (403, PROFILE_NOT_READY) => PROFILE_NOT_READY,
                (404, _) => "unknown path",
                (405, _) => "method not allowed",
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
        let mut reply = store::handle(
            &service.config,
            &service.keeper,
            &service.memory,
            deadline,
            (&who, &login),
            action,
            &body,
        );
        let owner = matches!(who, Who::Owner) && reply.0 == 200;
        if let Some(delivery) = service.delivery.as_ref().filter(|_| owner) {
            delivery.say(action, &mut reply.1);
        }
        reply
    };
    let mut reply = in_turn(writes, limit, work).await;
    if action == Action::State && reply.0 == 200 {
        reply.1["login_header"] = head.headers.contains_key(LOGIN_HEADER).into();
    }
    send(reply)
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
            Who::Reader(_) => action == Action::Profile,
            Who::Other => false,
        };
        if !may {
            return Err((403, "the login may not write this"));
        }
        // A present header binds the write to the login the page made it for.
        if headers.contains_key(LOGIN_HEADER) {
            if one(headers, LOGIN_HEADER) != Some(login) {
                return Err((
                    403,
                    "the write's login header is invalid or names another login",
                ));
            }
        } else if action == Action::Profile {
            return Err((403, PROFILE_NOT_READY));
        } else if action == Action::Setting {
            return Err((403, "settings edits are not set up yet"));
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
#[path = "serve_tests.rs"]
mod tests;
